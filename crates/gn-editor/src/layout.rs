//! Distribución fija de paneles del editor (5f etapa 2): a partir del
//! tamaño de la ventana en puntos de egui, calcula el rectángulo de
//! cada panel. Proporciones respecto a la ventana en ese momento: la
//! barra de menú ocupa 1/36 del alto (mínimo 24 pt) a todo el ancho;
//! Jerarquía y Componentes, 1/4 del ancho cada uno a los lados; el
//! Explorador, solo bajo el Viewport, 1/3 del alto; el Viewport, el
//! resto. Sin huecos ni solapes y sin bordes arrastrables: al cambiar
//! el tamaño de la ventana, todo se recalcula solo. Con el mínimo de
//! ventana 1200x720 los laterales nunca bajan de 300 pt. Función pura:
//! la ventana real la consume en `app::editor_panels` y los tests la
//! verifican contra los rectángulos reales que egui asigna.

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

/// Alto de la barra de menú: 1/36 del alto de la ventana, con un
/// mínimo de 24 pt (y sin pasar nunca del alto de la ventana).
pub fn menu_height(window_height: f32) -> f32 {
    (window_height / 36.0).max(24.0).min(window_height.max(0.0))
}

/// Ancho de cada panel lateral: 1/4 del ancho de la ventana.
pub fn side_width(window_width: f32) -> f32 {
    window_width / 4.0
}

/// Alto del Explorador: 1/3 del alto de la ventana, sin comerse el
/// Viewport en ventanas absurdamente bajas.
pub fn explorer_height(window_height: f32, menu_height: f32) -> f32 {
    (window_height / 3.0).min((window_height - menu_height).max(0.0))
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
        ] {
            let layout = panel_layout(egui::vec2(w, h));
            close(layout.menu.height(), (h / 36.0).max(24.0), "alto de menú");
            assert!(
                layout.menu.height() >= 24.0 - TOL,
                "el menú nunca baja de 24 pt en {w}x{h}"
            );
            close(layout.hierarchy.width(), w / 4.0, "ancho de Jerarquía");
            close(layout.components.width(), w / 4.0, "ancho de Componentes");
            close(layout.explorer.height(), h / 3.0, "alto del Explorador");
            close(
                layout.viewport.width(),
                w / 2.0,
                "ancho del Viewport (la mitad)",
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
                w / 2.0,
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
