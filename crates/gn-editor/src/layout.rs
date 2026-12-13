//! Distribución fija de paneles del editor (5f etapa 2, ajustada en
//! la validación en ventana): a partir del tamaño de la ventana en
//! puntos de egui, calcula el rectángulo de cada panel. Proporciones
//! respecto a la ventana en ese momento, como constantes con nombre
//! para cambiarlas en un número: la barra de menú ocupa
//! `MENU_HEIGHT_FRACTION` del alto (mínimo `MENU_MIN_HEIGHT`) a todo
//! el ancho; Jerarquía y Componentes, `SIDE_WIDTH_FRACTION` del ancho
//! cada uno a los lados; el Explorador, solo bajo el Viewport,
//! `EXPLORER_HEIGHT_FRACTION` del alto; el Viewport, el resto. Sin
//! huecos ni solapes y sin bordes arrastrables: al cambiar el tamaño
//! de la ventana, todo se recalcula solo. Con el mínimo de ventana
//! 1200x720 los laterales miden 225 pt. Función pura: la ventana real
//! la consume en `app::editor_panels` y los tests la verifican contra
//! los rectángulos reales que egui asigna.

use eframe::egui;

/// Rectángulos de los cinco paneles para un tamaño de ventana dado
/// (puntos de egui, origen en la esquina superior izquierda).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PanelLayout {
    pub menu: egui::Rect,
    pub hierarchy: egui::Rect,
    pub components: egui::Rect,
    pub explorer: egui::Rect,
    pub viewport: egui::Rect,
}

/// Fracción del ancho de la ventana para cada panel lateral
/// (Jerarquía y Componentes): 3/16 (tras dos ajustes en ventana:
/// 1/4 era demasiado grande, 1/8 se quedó pequeño).
pub const SIDE_WIDTH_FRACTION: f32 = 3.0 / 16.0;
/// Fracción del alto de la ventana para el Explorador: 1/4.
pub const EXPLORER_HEIGHT_FRACTION: f32 = 1.0 / 4.0;
/// Fracción del alto de la ventana para la barra de menú: 1/24.
pub const MENU_HEIGHT_FRACTION: f32 = 1.0 / 24.0;
/// Alto mínimo de la barra de menú, en puntos de egui.
pub const MENU_MIN_HEIGHT: f32 = 30.0;

/// Alto de la barra de menú: `MENU_HEIGHT_FRACTION` del alto de la
/// ventana, con un mínimo de `MENU_MIN_HEIGHT` (y sin pasar nunca del
/// alto de la ventana).
pub fn menu_height(window_height: f32) -> f32 {
    (window_height * MENU_HEIGHT_FRACTION)
        .max(MENU_MIN_HEIGHT)
        .min(window_height.max(0.0))
}

/// Ancho de cada panel lateral: `SIDE_WIDTH_FRACTION` del ancho.
pub fn side_width(window_width: f32) -> f32 {
    window_width * SIDE_WIDTH_FRACTION
}

/// Alto del Explorador: `EXPLORER_HEIGHT_FRACTION` del alto de la
/// ventana, sin comerse el Viewport en ventanas absurdamente bajas.
pub fn explorer_height(window_height: f32, menu_height: f32) -> f32 {
    (window_height * EXPLORER_HEIGHT_FRACTION).min((window_height - menu_height).max(0.0))
}

/// Distribución de paneles para `window_size` (puntos de egui).
pub fn panel_layout(window_size: egui::Vec2) -> PanelLayout {
    let (width, height) = (window_size.x.max(0.0), window_size.y.max(0.0));
    let menu_h = menu_height(height);
    let side_w = side_width(width);
    let explorer_h = explorer_height(height, menu_h);
    let rect = |x0: f32, y0: f32, x1: f32, y1: f32| {
        egui::Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1))
    };
    PanelLayout {
        menu: rect(0.0, 0.0, width, menu_h),
        hierarchy: rect(0.0, menu_h, side_w, height),
        components: rect(width - side_w, menu_h, width, height),
        explorer: rect(side_w, height - explorer_h, width - side_w, height),
        viewport: rect(side_w, menu_h, width - side_w, height - explorer_h),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tolerancia documental para las proporciones: los tercios y
    /// cuartos en f32 se comparan con 0.5 pt de margen (no hay
    /// redondeo a píxeles en esta capa: todo son puntos de egui).
    const TOL: f32 = 0.5;

    fn close(actual: f32, expected: f32, what: &str) {
        assert!(
            (actual - expected).abs() <= TOL,
            "{what}: actual {actual} vs esperado {expected}"
        );
    }

    #[test]
    fn proportions_hold_at_several_window_sizes() {
        for (w, h) in [
            (1200.0, 720.0),
            (1600.0, 900.0),
            (1920.0, 1080.0),
            (1234.0, 789.0),
            // Bajo el mínimo real de ventana: manda el mínimo de 30 pt
            // de la barra (600/24 = 25 < 30) y la función sigue bien.
            (1100.0, 600.0),
        ] {
            let layout = panel_layout(egui::vec2(w, h));
            close(layout.menu.height(), (h / 24.0).max(30.0), "alto de menú");
            assert!(
                layout.menu.height() >= 30.0 - TOL,
                "el menú nunca baja de 30 pt en {w}x{h}"
            );
            close(
                layout.hierarchy.width(),
                w * 3.0 / 16.0,
                "ancho de Jerarquía (3/16)",
            );
            close(
                layout.components.width(),
                w * 3.0 / 16.0,
                "ancho de Componentes (3/16)",
            );
            close(
                layout.explorer.height(),
                h / 4.0,
                "alto del Explorador (1/4)",
            );
            close(
                layout.viewport.width(),
                w * 5.0 / 8.0,
                "ancho del Viewport (el resto: 5/8)",
            );
            close(
                layout.viewport.height(),
                h - layout.menu.height() - layout.explorer.height(),
                "alto del Viewport (lo que queda)",
            );
            close(
                layout.menu.width(),
                w,
                "la barra de menú cubre todo el ancho",
            );
            close(
                layout.explorer.width(),
                w * 5.0 / 8.0,
                "el Explorador va solo bajo el Viewport",
            );
        }
    }

    #[test]
    fn panels_cover_the_window_without_gaps_or_overlaps() {
        for (w, h) in [(1200.0, 720.0), (1600.0, 900.0), (1234.0, 789.0)] {
            let layout = panel_layout(egui::vec2(w, h));
            let rects = [
                layout.menu,
                layout.hierarchy,
                layout.components,
                layout.explorer,
                layout.viewport,
            ];
            // La suma de áreas cubre la ventana entera.
            let area: f32 = rects.iter().map(|rect| rect.width() * rect.height()).sum();
            assert!(
                (area - w * h).abs() <= 2.0,
                "{w}x{h}: suma de áreas {area} vs ventana {}",
                w * h
            );
            // Ningún par se solapa (intersección sin área).
            for (i, a) in rects.iter().enumerate() {
                for b in rects.iter().skip(i + 1) {
                    let overlap = a.intersect(*b);
                    assert!(
                        overlap.width() * overlap.height() <= TOL,
                        "{w}x{h}: solape entre {a:?} y {b:?} = {overlap:?}"
                    );
                }
            }
            // Esquinas de la ventana cubiertas por el panel correcto.
            assert_eq!(layout.menu.left(), 0.0);
            assert_eq!(layout.menu.top(), 0.0);
            assert_eq!(layout.hierarchy.bottom(), h);
            assert_eq!(layout.components.right(), w);
            assert_eq!(layout.explorer.bottom(), h);
            close(
                layout.viewport.top(),
                layout.menu.bottom(),
                "Viewport bajo el menú",
            );
            close(
                layout.viewport.bottom(),
                layout.explorer.top(),
                "Viewport sobre el Explorador",
            );
            close(
                layout.viewport.left(),
                layout.hierarchy.right(),
                "Viewport tras la Jerarquía",
            );
            close(
                layout.viewport.right(),
                layout.components.left(),
                "Viewport antes de Componentes",
            );
        }
    }
}
