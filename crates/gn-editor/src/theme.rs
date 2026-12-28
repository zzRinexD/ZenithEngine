//! Tema visual del editor (5f etapa 1): paleta sobria con un solo
//! color de acento, tipografía con jerarquía y estilo global de
//! widgets. Es el único sitio del editor con colores de interfaz: los
//! paneles no escriben literales de color sueltos, consultan estas
//! constantes o los visuales que `style()` instala en el contexto.
//! Los colores de eje X/Y/Z se conservan (son los de los gizmos) pero
//! también viven aquí. La fuente Inter (OFL, ver `assets/fonts/OFL.txt`)
//! se incrusta como recurso del editor: excepción deliberada a no
//! versionar binarios, porque sin ella la ventana se vería distinta en
//! cada máquina. Las etiquetas no son seleccionables con el ratón
//! (`interaction.selectable_labels = false`): en un editor no se
//! seleccionan textos como en una página web; los campos de edición
//! (`DragValue`/`TextEdit`) no se ven afectados.

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui;

/// Fondo base de la interfaz (#121212): paneles y, como texto, el
/// contraste sobre el acento (abajo).
pub const BASE_BG: egui::Color32 = egui::Color32::from_rgb(0x11, 0x11, 0x13);
/// Fondo de los paneles (Jerarquía, Componentes, Explorador).
pub const PANEL_BG: egui::Color32 = egui::Color32::from_rgb(0x14, 0x14, 0x17);

/// Zonas internas dentro de un mismo panel (árbol del Explorador,
/// contenedores internos): un paso por encima de la base.
pub const INNER_BG: egui::Color32 = egui::Color32::from_rgb(0x12, 0x12, 0x15);
/// Fondo del marco alrededor del Viewport (una capa más oscura).
pub const VIEWPORT_FRAME_BG: egui::Color32 = INNER_BG;
/// Fondo de la barra de menú superior (un tono por encima del panel).
pub const MENU_BG: egui::Color32 = PANEL_BG;
/// Fondo de los campos de edición y widgets inactivos.
pub const FIELD_BG: egui::Color32 = BASE_BG;

/// Superficies elevadas (widgets inactivos, tarjetas del Explorador).
pub const SURFACE_BG: egui::Color32 = egui::Color32::from_rgb(0x18, 0x18, 0x1B);

/// Borde sutil de las superficies elevadas.
pub const SURFACE_BORDER: egui::Color32 = egui::Color32::from_rgb(0x32, 0x36, 0x40);

/// Fondo de la cápsula de controles de simulación de la barra superior.
pub const CONTROL_BAR_BG: egui::Color32 = egui::Color32::from_rgb(0x0E, 0x0E, 0x10);

/// Marco del Viewport del área central (la pestaña Cámara no lo lleva).
pub const VIEWPORT_BORDER: egui::Color32 = egui::Color32::from_rgb(0x59, 0xA8, 0xFD);

/// Borde de la cápsula de controles de simulación.
pub const CONTROL_BAR_BORDER: egui::Color32 = egui::Color32::from_rgb(0x17, 0x17, 0x19);

/// Fondo de la barra de estado inferior.
pub const STATUS_BAR_BG: egui::Color32 = egui::Color32::from_rgb(0x15, 0x17, 0x1B);

/// Fondo de las tarjetas de archivo del Explorador.
pub const EXPLORER_CARD_BG: egui::Color32 = SURFACE_BG;

/// Fondo de las cabeceras de componentes del Inspector.
pub const COMPONENT_HEADER_BG: egui::Color32 = SURFACE_BG;

// --- Consola Errores / Logs (120): tintes de tarjetas y tracebacks ---
pub const CONSOLE_ERROR_BG: egui::Color32 = egui::Color32::from_rgb(0x2A, 0x16, 0x19);
pub const CONSOLE_ERROR_BORDER: egui::Color32 = egui::Color32::from_rgb(0x7F, 0x2D, 0x34);
pub const CONSOLE_WARN_BG: egui::Color32 = egui::Color32::from_rgb(0x2A, 0x21, 0x16);
pub const CONSOLE_WARN_BORDER: egui::Color32 = egui::Color32::from_rgb(0x7A, 0x5A, 0x24);
pub const CONSOLE_INFO_BG: egui::Color32 = egui::Color32::from_rgb(0x18, 0x19, 0x1E);
pub const CONSOLE_INFO_BORDER: egui::Color32 = egui::Color32::from_rgb(0x2E, 0x30, 0x38);
pub const CONSOLE_BADGE_ERROR_BG: egui::Color32 = egui::Color32::from_rgb(0x4A, 0x1D, 0x22);
pub const CONSOLE_BADGE_WARN_BG: egui::Color32 = egui::Color32::from_rgb(0x3A, 0x2C, 0x16);
pub const CONSOLE_BADGE_INFO_BG: egui::Color32 = egui::Color32::from_rgb(0x1E, 0x2A, 0x3D);
pub const CONSOLE_ERROR_TEXT: egui::Color32 = egui::Color32::from_rgb(0xF0, 0x80, 0x80);
pub const CONSOLE_WARN_TEXT: egui::Color32 = egui::Color32::from_rgb(0xE8, 0xB4, 0x5A);
pub const CONSOLE_INFO_TEXT: egui::Color32 = egui::Color32::from_rgb(0xC9, 0xCE, 0xD8);
pub const CONSOLE_BADGE_RED: egui::Color32 = egui::Color32::from_rgb(0xE5, 0x48, 0x4D);
pub const CONSOLE_LOCATION: egui::Color32 = egui::Color32::from_rgb(0xC9, 0xA9, 0x7B);
pub const CONSOLE_TRACEBACK_BG: egui::Color32 = egui::Color32::from_rgb(0x14, 0x17, 0x1F);
pub const CONSOLE_TRACEBACK_BORDER: egui::Color32 = egui::Color32::from_rgb(0x26, 0x2B, 0x36);
pub const CONSOLE_TRACEBACK_TEXT: egui::Color32 = egui::Color32::from_rgb(0xB8, 0xC0, 0xCC);
/// Fondo al pasar el cursor sobre un widget/fila no seleccionada.
pub const HOVER_BG: egui::Color32 = egui::Color32::from_rgb(0x1F, 0x20, 0x24);
/// Único color de acento (#3B82F6): selección, activo y hover marcado.
pub const ACCENT: egui::Color32 = egui::Color32::from_rgb(0x37, 0x77, 0xDF);

/// Acento secundario: hover suave, resaltados secundarios y bordes
/// activos (nunca como fondo de texto, que no daría contraste).
pub const ACCENT_SECONDARY: egui::Color32 = egui::Color32::from_rgb(0x4E, 0x79, 0xAB);
/// Acento cuando se usa como texto sobre fondo oscuro.
pub const ACCENT_TEXT: egui::Color32 = egui::Color32::from_rgb(127, 176, 255);
/// Frustum de la cámara seleccionada en el Viewport: azul claro brillante.
pub const CAMERA_FRUSTUM: egui::Color32 = egui::Color32::from_rgb(190, 220, 255);
/// Texto normal sobre los fondos del tema (#EDEDED).
pub const TEXT_NORMAL: egui::Color32 = egui::Color32::from_rgb(237, 237, 237);
/// Texto secundario (títulos de panel, marcadores): una versión
/// atenuada del texto normal, todavía legible sobre el fondo de panel.
pub const TEXT_MUTED: egui::Color32 = egui::Color32::from_rgb(154, 154, 154);
/// Texto sobre el acento (fila seleccionada, botón activo): negro.
/// Con el acento exacto #3777DF ni el blanco ni el gris oscuro llegan
/// al 4.5:1 del test; el negro es lo que más se acerca posible (el
/// umbral del test no baja; ver el test de contraste).
pub const SELECTION_TEXT: egui::Color32 = egui::Color32::BLACK;
/// Tinte identidad al pintar la textura del Viewport (sin oscurecerla).
pub const TEXTURE_TINT: egui::Color32 = egui::Color32::WHITE;
/// Separadores y bordes sutiles.
pub const BORDER: egui::Color32 = egui::Color32::from_rgb(46, 46, 46);
/// Borde de los paneles del editor (#262626, ajustado en ventana tras
/// probar #EDEDED: era demasiado fuerte): enmarca cada tarjeta del
/// layout.
pub const PANEL_BORDER: egui::Color32 = egui::Color32::from_rgb(0x26, 0x26, 0x26);
/// Radio de las esquinas de los paneles: punto medio entre recto y
/// demasiado redondeado.
pub const PANEL_RADIUS: u8 = 6;
/// Amarillo del sol: marcador de la luz (5e) e icono de luz de la
/// Jerarquía (5d), un solo tono en los dos sitios.
pub const SUN_YELLOW: egui::Color32 = egui::Color32::from_rgb(250, 210, 90);
/// Aviso de «la selección está dentro de esta fila plegada» (5d).
pub const SELECTION_HIDDEN: egui::Color32 = egui::Color32::from_rgb(240, 180, 90);
/// Eje X (rojo), Y (verde), Z (azul): los colores de siempre del
/// gizmo y del Inspector (5b/5c), centralizados aquí.
pub const AXIS_X: egui::Color32 = egui::Color32::from_rgb(255, 90, 90);
pub const AXIS_Y: egui::Color32 = egui::Color32::from_rgb(110, 230, 110);
pub const AXIS_Z: egui::Color32 = egui::Color32::from_rgb(110, 160, 255);
/// Caras del cubo isométrico del icono de malla en la Jerarquía (5d).
pub const MESH_ICON_TOP: egui::Color32 = egui::Color32::from_rgb(170, 200, 240);
pub const MESH_ICON_LEFT: egui::Color32 = egui::Color32::from_rgb(110, 160, 220);
pub const MESH_ICON_RIGHT: egui::Color32 = egui::Color32::from_rgb(70, 110, 170);
/// Icono de imagen en el Explorador: verde suave, distinto del acento.
pub const FILE_IMAGE: egui::Color32 = egui::Color32::from_rgb(120, 200, 140);
/// Carpeta organizativa en la Jerarquía: ámbar suave, distinto de la luz.
pub const FOLDER_ICON: egui::Color32 = egui::Color32::from_rgb(230, 190, 120);
/// Icono de script en el Explorador: naranja cálido.
pub const FILE_SCRIPT: egui::Color32 = egui::Color32::from_rgb(230, 180, 120);
/// Icono de audio en el Explorador: violeta suave.
pub const FILE_AUDIO: egui::Color32 = egui::Color32::from_rgb(200, 140, 220);
/// Triángulo de ejecutar del botón de Play (verde).
pub const PLAY_GREEN: egui::Color32 = egui::Color32::from_rgb(0x78, 0xE6, 0xA0);

/// Contorno wireframe de las formas de colisión en el Viewport
/// (#22C55E): verde suave, distinto del verde del eje Y y del de Play.
pub const COLLIDER_GREEN: egui::Color32 = egui::Color32::from_rgb(0x22, 0xC5, 0x5E);

/// Cuadrado de parar del botón de ejecución (rojo).
pub const STOP_RED: egui::Color32 = egui::Color32::from_rgb(235, 90, 90);

/// Texto de error sobre fondo oscuro (avisos del Inspector).
pub const ERROR_TEXT: egui::Color32 = egui::Color32::from_rgb(240, 120, 120);

// --- Editor de código Lua (pestaña hermana de Viewport y Cámara) ---------

/// Fondo del área de código (#18181B).
pub const CODE_BG: egui::Color32 = egui::Color32::from_rgb(0x18, 0x18, 0x1B);
/// Fondo de la columna de números de línea (#121214), un paso más oscuro.
pub const CODE_GUTTER_BG: egui::Color32 = egui::Color32::from_rgb(0x12, 0x12, 0x14);
/// Texto normal del código.
pub const CODE_TEXT: egui::Color32 = egui::Color32::from_rgb(0xE6, 0xE6, 0xEA);
/// Palabras clave de Lua: azul/violeta suave.
pub const CODE_KEYWORD: egui::Color32 = egui::Color32::from_rgb(0xC7, 0x92, 0xEA);
/// API del motor expuesta a los scripts: cian/turquesa.
pub const CODE_API: egui::Color32 = egui::Color32::from_rgb(0x5F, 0xD3, 0xC4);
/// Strings: verde suave.
pub const CODE_STRING: egui::Color32 = egui::Color32::from_rgb(0xA8, 0xD0, 0x8D);
/// Números: naranja claro.
pub const CODE_NUMBER: egui::Color32 = egui::Color32::from_rgb(0xE8, 0xA8, 0x7C);
/// Comentarios `--`: gris apagado.
pub const CODE_COMMENT: egui::Color32 = egui::Color32::from_rgb(0x7A, 0x7A, 0x85);

const INTER_REGULAR: &[u8] = include_bytes!("../assets/fonts/Inter-Regular.ttf");
const INTER_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/Inter-SemiBold.ttf");

/// Nombre de familia de la Inter normal (el texto corriente).
pub const FONT_REGULAR: &str = "Inter";
/// Nombre de familia de la Inter seminegrita (títulos discretos).
pub const FONT_SEMIBOLD: &str = "InterSemiBold";

/// Luminancia relativa WCAG de un color (para el contraste).
fn relative_luminance(color: egui::Color32) -> f32 {
    let linear = |channel: u8| -> f32 {
        let c = channel as f32 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(color.r()) + 0.7152 * linear(color.g()) + 0.0722 * linear(color.b())
}

/// Contraste WCAG entre dos colores: 1.0 (iguales) a 21.0 (blanco
/// sobre negro). Función pura, testeada con la paleta del tema.
pub fn contrast_ratio(foreground: egui::Color32, background: egui::Color32) -> f32 {
    let (lighter, darker) = {
        let a = relative_luminance(foreground);
        let b = relative_luminance(background);
        if a >= b { (a, b) } else { (b, a) }
    };
    (lighter + 0.05) / (darker + 0.05)
}

/// Rutas candidatas de fuentes del sistema con glifos CJK y cirílicos.
/// Solo se cargan las que existan en disco (D150).
fn system_fallback_paths() -> Vec<PathBuf> {
    if cfg!(target_os = "windows") {
        let windows_dir = std::env::var_os("SystemRoot")
            .or_else(|| std::env::var_os("WINDIR"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let fonts_dir = windows_dir.join("Fonts");
        [
            "msgothic.ttc",
            "yuGothM.ttc",
            "msyh.ttc",
            "msjh.ttc",
            "malgun.ttf",
            "segoeui.ttf",
            "arial.ttf",
        ]
        .into_iter()
        .map(|file| fonts_dir.join(file))
        .collect()
    } else {
        [
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/TTF/DejaVuSans.ttf",
            "/usr/share/fonts/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
            "/usr/share/fonts/noto/NotoSans-Regular.ttf",
            "/usr/share/fonts/opentype/noto/NotoSans-Regular.otf",
            "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
            "/usr/share/fonts/liberation/LiberationSans-Regular.ttf",
            "/usr/share/fonts/truetype/freefont/FreeSans.ttf",
        ]
        .into_iter()
        .map(PathBuf::from)
        .collect()
    }
}

/// Añade las fuentes de respaldo al final de las tres familias que usa la
/// interfaz: proporcional, títulos seminegrita y monoespaciada. Así egui
/// recurre a ellas para cualquier glifo que Inter o la monoespaciada no
/// cubran (ruso, japonés, chino, coreano) también en títulos, consola y
/// terminal.
fn attach_system_fallbacks(definitions: &mut egui::FontDefinitions, fallback_names: &[String]) {
    let families = [
        egui::FontFamily::Proportional,
        egui::FontFamily::Monospace,
        egui::FontFamily::Name(FONT_SEMIBOLD.into()),
    ];
    for family in families {
        if let Some(entries) = definitions.families.get_mut(&family) {
            entries.extend(fallback_names.iter().cloned());
        }
    }
}

/// Definiciones de fuentes del editor: Inter (regular y seminegrita)
/// al frente de la familia proporcional, con las fuentes de egui
/// detrás como reserva para cualquier glifo que faltara. Las fuentes
/// del sistema para CJK y cirílico se añaden a todas las familias.
pub fn font_definitions() -> egui::FontDefinitions {
    let mut definitions = egui::FontDefinitions::default();
    definitions.font_data.insert(
        FONT_REGULAR.to_owned(),
        Arc::new(egui::FontData::from_static(INTER_REGULAR)),
    );
    definitions.font_data.insert(
        FONT_SEMIBOLD.to_owned(),
        Arc::new(egui::FontData::from_static(INTER_SEMIBOLD)),
    );
    if let Some(proportional) = definitions
        .families
        .get_mut(&egui::FontFamily::Proportional)
    {
        proportional.insert(0, FONT_REGULAR.to_owned());
    }
    // La familia con nombre propio necesita su entrada en el mapa de
    // familias (si no, egui no encuentra ninguna fuente para ella y
    // los títulos salen como cuadrados): seminegrita delante y la
    // regular detrás como reserva de glifos.
    definitions.families.insert(
        egui::FontFamily::Name(FONT_SEMIBOLD.into()),
        vec![FONT_SEMIBOLD.to_owned(), FONT_REGULAR.to_owned()],
    );

    // Fuentes de respaldo del sistema para CJK y cirílico (D150): se
    // registran solo si existen en disco, así el editor compila y corre en
    // cualquier plataforma sin depender de ellas.
    let mut fallback_names = Vec::new();
    for (index, path) in system_fallback_paths().iter().enumerate() {
        if let Ok(bytes) = std::fs::read(path) {
            let name = format!("system_fallback_{index}");
            definitions
                .font_data
                .insert(name.clone(), Arc::new(egui::FontData::from_owned(bytes)));
            fallback_names.push(name);
        }
    }
    attach_system_fallbacks(&mut definitions, &fallback_names);

    definitions
}

/// Estilo global del editor (5f etapa 1): visuales oscuros propios,
/// jerarquía tipográfica, espaciados sobrios y etiquetas no
/// seleccionables. Es el estilo que la app pone al arrancar (ver
/// [`apply`]); los tests de UI lo usan tal cual.
pub fn style() -> egui::Style {
    let mut style = egui::Style {
        visuals: egui::Visuals::dark(),
        ..Default::default()
    };
    let visuals = &mut style.visuals;
    // El fondo de la ventana es la base; las tarjetas de panel se pintan
    // encima con PANEL_BG.
    visuals.panel_fill = BASE_BG;
    visuals.window_fill = BASE_BG;
    visuals.extreme_bg_color = BASE_BG;
    visuals.selection.bg_fill = ACCENT;
    visuals.selection.stroke = egui::Stroke::new(1.0, SELECTION_TEXT);
    visuals.hyperlink_color = ACCENT_TEXT;

    let stroke = egui::Stroke::new(1.0, SURFACE_BORDER);
    let radius = egui::CornerRadius::same(5);
    let widget = |bg_fill: egui::Color32, weak: egui::Color32, fg: egui::Color32| {
        egui::style::WidgetVisuals {
            bg_fill,
            weak_bg_fill: weak,
            bg_stroke: stroke,
            corner_radius: radius,
            fg_stroke: egui::Stroke::new(1.0, fg),
            expansion: 0.0,
        }
    };
    visuals.widgets.noninteractive = widget(PANEL_BG, egui::Color32::TRANSPARENT, TEXT_NORMAL);
    visuals.widgets.inactive = widget(SURFACE_BG, SURFACE_BG, TEXT_NORMAL);
    visuals.widgets.hovered = widget(HOVER_BG, HOVER_BG, TEXT_NORMAL);
    // Borde activo con el acento secundario (hover y resaltados).
    visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, ACCENT_SECONDARY);
    visuals.widgets.active = widget(ACCENT, ACCENT, SELECTION_TEXT);
    visuals.widgets.open = widget(HOVER_BG, HOVER_BG, TEXT_NORMAL);

    // Jerarquía tipográfica: título de panel discreto, cuerpo cómodo.
    style.text_styles.insert(
        egui::TextStyle::Heading,
        egui::FontId::new(17.0, egui::FontFamily::Name(FONT_SEMIBOLD.into())),
    );
    style
        .text_styles
        .insert(egui::TextStyle::Body, egui::FontId::proportional(13.5));
    style
        .text_styles
        .insert(egui::TextStyle::Button, egui::FontId::proportional(13.0));
    style.text_styles.insert(
        egui::TextStyle::Name("PanelTitle".into()),
        egui::FontId::new(11.0, egui::FontFamily::Name(FONT_SEMIBOLD.into())),
    );

    style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    style.spacing.button_padding = egui::vec2(8.0, 4.0);
    style.spacing.scroll.bar_width = 8.0;

    // En un editor las etiquetas y títulos no se seleccionan con el
    // ratón (los campos de edición no se ven afectados por esto).
    style.interaction.selectable_labels = false;
    style
}

/// Aplica el tema al arrancar: fuentes Inter más estilo global. La
/// única vía de la app real (y la que usan los tests de UI sobre el
/// estilo real).
pub fn apply(ctx: &egui::Context) {
    ctx.set_fonts(font_definitions());
    ctx.set_style_of(egui::Theme::Dark, style());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contrast_ratio_known_extremes() {
        let ratio = contrast_ratio(egui::Color32::WHITE, egui::Color32::BLACK);
        assert!((ratio - 21.0).abs() < 0.1, "blanco sobre negro: {ratio}");
        let same = contrast_ratio(PANEL_BG, PANEL_BG);
        assert!((same - 1.0).abs() < 1e-6, "el mismo color da 1: {same}");
    }

    #[test]
    fn normal_text_passes_contrast_on_every_background_it_uses() {
        // Mínimo razonable para texto normal (WCAG AA): 4.5.
        for bg in [PANEL_BG, FIELD_BG, VIEWPORT_FRAME_BG, HOVER_BG] {
            let ratio = contrast_ratio(TEXT_NORMAL, bg);
            assert!(
                ratio >= 4.5,
                "texto normal sobre {bg:?}: contraste {ratio} < 4.5"
            );
        }
        let muted = contrast_ratio(TEXT_MUTED, PANEL_BG);
        assert!(
            muted >= 4.5,
            "texto secundario (títulos) sobre panel: contraste {muted} < 4.5"
        );
        let on_accent = contrast_ratio(SELECTION_TEXT, ACCENT);
        assert!(
            on_accent >= 4.5,
            "texto de selección sobre el acento: contraste {on_accent} < 4.5"
        );
        let accent_text = contrast_ratio(ACCENT_TEXT, PANEL_BG);
        assert!(
            accent_text >= 4.5,
            "acento como texto sobre panel: contraste {accent_text} < 4.5"
        );
    }

    /// Las etiquetas no se seleccionan con el tema de la app (5f):
    /// arrastrar sobre un título no produce ninguna selección
    /// asentada, mientras que con el estilo por defecto de egui sí
    /// selecciona el título (control del propio test). Los campos de
    /// edición no se ven afectados (su selección la gestiona TextEdit).
    #[test]
    fn labels_are_not_selectable_with_the_app_theme() {
        fn copied_after_dragging_over_the_title(apply_theme: bool) -> String {
            let ctx = egui::Context::default();
            if apply_theme {
                apply(&ctx);
            }
            let mut time = 0.0;
            let mut frame = |events: Vec<egui::Event>| {
                time += 0.016;
                let input = egui::RawInput {
                    events,
                    time: Some(time),
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(300.0, 200.0),
                    )),
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.heading("Jerarquía");
                    });
                });
                output.textures_delta.clear();
                output
            };
            // Asentar el layout y localizar el texto del título.
            let mut output = frame(Vec::new());
            for _ in 0..2 {
                output = frame(Vec::new());
            }
            let (pos, size) = output
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::epaint::Shape::Text(text) if text.galley.text() == "Jerarquía" => {
                        Some((text.pos, text.galley.size()))
                    }
                    _ => None,
                })
                .next()
                .expect("el titulo debe pintarse");
            let start = egui::pos2(pos.x + 2.0, pos.y + size.y / 2.0);
            let end = egui::pos2(pos.x + size.x - 2.0, pos.y + size.y / 2.0);
            let modifiers = egui::Modifiers::default();
            // Al soltar tras arrastrar, egui emite
            // OutputCommand::TextSelectionSettled con el texto
            // seleccionado: eso es lo que se mide en los dos casos.
            let mut settled: Vec<String> = Vec::new();
            let collect = |output: &egui::FullOutput, settled: &mut Vec<String>| {
                for command in &output.platform_output.commands {
                    if let egui::OutputCommand::TextSelectionSettled(text) = command {
                        settled.push(text.clone());
                    }
                }
            };
            let output = frame(vec![egui::Event::PointerMoved(start)]);
            collect(&output, &mut settled);
            let output = frame(vec![egui::Event::PointerButton {
                pos: start,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers,
            }]);
            collect(&output, &mut settled);
            let output = frame(vec![egui::Event::PointerMoved(end)]);
            collect(&output, &mut settled);
            let output = frame(vec![egui::Event::PointerButton {
                pos: end,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers,
            }]);
            collect(&output, &mut settled);
            let output = frame(Vec::new());
            collect(&output, &mut settled);
            settled.join("")
        }

        assert_eq!(
            copied_after_dragging_over_the_title(false),
            "Jerarquía",
            "control: con el estilo por defecto de egui el titulo si se selecciona al arrastrar"
        );
        assert_eq!(
            copied_after_dragging_over_the_title(true),
            "",
            "con el tema de la app el titulo no se selecciona al arrastrar"
        );
    }

    fn ui_families() -> [(&'static str, egui::FontId); 3] {
        [
            ("proportional", egui::FontId::proportional(14.0)),
            (
                "InterSemiBold",
                egui::FontId::new(17.0, egui::FontFamily::Name(FONT_SEMIBOLD.into())),
            ),
            ("monospace", egui::FontId::monospace(12.0)),
        ]
    }

    #[test]
    fn fuentes_de_respaldo_se_aplican_a_todas_las_familias() {
        let fallback_names = vec![
            "system_fallback_0".to_string(),
            "system_fallback_1".to_string(),
        ];
        let mut definitions = egui::FontDefinitions::default();
        definitions.families.insert(
            egui::FontFamily::Name(FONT_SEMIBOLD.into()),
            vec![FONT_SEMIBOLD.to_owned(), FONT_REGULAR.to_owned()],
        );
        attach_system_fallbacks(&mut definitions, &fallback_names);
        for family in [
            egui::FontFamily::Proportional,
            egui::FontFamily::Monospace,
            egui::FontFamily::Name(FONT_SEMIBOLD.into()),
        ] {
            let entries = definitions
                .families
                .get(&family)
                .unwrap_or_else(|| panic!("falta la familia {family:?}"));
            for name in &fallback_names {
                assert!(
                    entries.contains(name),
                    "la familia {family:?} no incluye la fuente de respaldo {name}"
                );
            }
        }

        // En una máquina con fuentes del sistema, las cargadas de verdad
        // también deben quedar en las tres familias.
        let real = font_definitions();
        let loaded: Vec<String> = real
            .font_data
            .keys()
            .filter(|name| name.starts_with("system_fallback_"))
            .cloned()
            .collect();
        if !loaded.is_empty() {
            for family in [
                egui::FontFamily::Proportional,
                egui::FontFamily::Monospace,
                egui::FontFamily::Name(FONT_SEMIBOLD.into()),
            ] {
                let entries = real
                    .families
                    .get(&family)
                    .unwrap_or_else(|| panic!("falta la familia {family:?}"));
                for name in &loaded {
                    assert!(
                        entries.contains(name),
                        "la familia {family:?} no incluye la fuente de respaldo {name}"
                    );
                }
            }
        }
    }

    #[test]
    fn inter_covers_every_character_the_ui_can_show() {
        let mut fonts = egui::epaint::Fonts::new(
            egui::epaint::text::TextOptions::default(),
            font_definitions(),
        );
        let families = ui_families();
        let mut missing = std::collections::BTreeSet::new();
        for locale in gn_i18n::Locale::ALL {
            let i18n = gn_i18n::I18n::new(locale);
            for key in gn_i18n::TextKey::ALL {
                for c in i18n.t(key).chars() {
                    for (family_name, font_id) in &families {
                        if !fonts.has_glyph(font_id, c) {
                            missing.insert(format!("{family_name}/{locale:?}: {c:?}"));
                        }
                    }
                }
            }
        }
        // Y lo que pintan los campos numéricos y formatos habituales.
        for c in "0123456789.,:()+-…".chars() {
            for (family_name, font_id) in &families {
                if !fonts.has_glyph(font_id, c) {
                    missing.insert(format!("{family_name}/común: {c:?}"));
                }
            }
        }
        assert!(
            missing.is_empty(),
            "faltan glifos en las fuentes de la UI ({}): {:?}",
            missing.len(),
            missing.iter().take(20).collect::<Vec<_>>()
        );
    }
}
