//! Distribución fija de paneles del editor (5f etapa 2, ajustada en
//! la validación en ventana y separada en tarjetas en la revisión de
//! interfaz): a partir del tamaño de la ventana en puntos de egui,
//! calcula el rectángulo de cada panel. Proporciones respecto a la
//! ventana en ese momento, como constantes con nombre para cambiarlas
//! en un número: la barra de menú ocupa `MENU_HEIGHT_FRACTION` del alto
//! (mínimo `MENU_MIN_HEIGHT`) a todo el ancho; la Jerarquía
//! `HIERARCHY_WIDTH_FRACTION` del ancho a la izquierda y Componentes
//! `COMPONENTS_WIDTH_FRACTION` a la derecha; el Explorador, solo bajo el
//! Viewport, `EXPLORER_HEIGHT_FRACTION` del alto; el Viewport, el resto.
//! Cada panel se separa de sus vecinos `PANEL_GAP` puntos (mitad en cada
//! lado) para que sus bordes redondeados no se toquen: sin solapes y sin
//! bordes arrastrables; al cambiar el tamaño de la ventana, todo se
//! recalcula solo. Con el mínimo de ventana 1200x720 la Jerarquía mide
//! 195 pt y Componentes 225 pt. Función pura: la ventana real la
//! consume en `app::editor_panels` y los tests la verifican contra los
//! rectángulos reales que egui asigna.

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
    /// Barra de estado inferior (telemetría), pegada al borde.
    pub status: egui::Rect,
}

/// Fracción del ancho de la ventana para la Jerarquía: 13/80 (2/16 un
/// 30 % más ancho, a petición del director).
pub const HIERARCHY_WIDTH_FRACTION: f32 = 13.0 / 80.0;
/// Fracción del ancho de la ventana para Componentes: 3/16 (tras dos
/// ajustes en ventana: 1/4 era demasiado grande, 1/8 se quedó pequeño).
pub const COMPONENTS_WIDTH_FRACTION: f32 = 3.0 / 16.0;
/// Fracción del alto de la ventana para el Explorador: 11/40 (1/4
/// un 10 % más alto, a petición del director).
pub const EXPLORER_HEIGHT_FRACTION: f32 = 11.0 / 40.0;
/// Fracción del alto de la ventana para la barra de menú: 1/24.
pub const MENU_HEIGHT_FRACTION: f32 = 1.0 / 24.0;
/// Alto mínimo de la barra de menú, en puntos de egui.
pub const MENU_MIN_HEIGHT: f32 = 30.0;
/// Separación entre paneles vecinos, en puntos de egui (la mitad se
/// recorta de cada lado): deja aire para los bordes redondeados.
pub const PANEL_GAP: f32 = 8.0;
/// Alto de la barra de estado inferior (telemetría), en puntos.
pub const STATUS_HEIGHT: f32 = 22.0;

/// Alto de la barra de menú: `MENU_HEIGHT_FRACTION` del alto de la
/// ventana, con un mínimo de `MENU_MIN_HEIGHT` (y sin pasar nunca del
/// alto de la ventana).
pub fn menu_height(window_height: f32) -> f32 {
    (window_height * MENU_HEIGHT_FRACTION)
        .max(MENU_MIN_HEIGHT)
        .min(window_height.max(0.0))
}

/// Ancho de la Jerarquía: `HIERARCHY_WIDTH_FRACTION` del ancho.
pub fn hierarchy_width(window_width: f32) -> f32 {
    window_width * HIERARCHY_WIDTH_FRACTION
}

/// Ancho de Componentes: `COMPONENTS_WIDTH_FRACTION` del ancho.
pub fn components_width(window_width: f32) -> f32 {
    window_width * COMPONENTS_WIDTH_FRACTION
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
    let hierarchy_w = hierarchy_width(width);
    let components_w = components_width(width);
    let explorer_h = explorer_height(height, menu_h);
    let rect = |x0: f32, y0: f32, x1: f32, y1: f32| {
        egui::Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1))
    };
    // Mitad del hueco por lado: las tarjetas no se tocan y sus
    // esquinas redondeadas quedan limpias.
    let gap = PANEL_GAP / 2.0;
    let inset = |rect: egui::Rect| rect.shrink(gap);
    // La barra de estado ocupa el borde inferior: los paneles acaban encima.
    let content_bottom = (height - STATUS_HEIGHT).max(menu_h);
    PanelLayout {
        menu: inset(rect(0.0, 0.0, width, menu_h)),
        hierarchy: inset(rect(0.0, menu_h, hierarchy_w, content_bottom)),
        components: inset(rect(width - components_w, menu_h, width, content_bottom)),
        explorer: inset(rect(
            hierarchy_w,
            content_bottom - explorer_h,
            width - components_w,
            content_bottom,
        )),
        viewport: inset(rect(
            hierarchy_w,
            menu_h,
            width - components_w,
            content_bottom - explorer_h,
        )),
        status: inset(rect(0.0, content_bottom, width, height)),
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
            let gap = PANEL_GAP;
            close(
                layout.menu.height(),
                (h / 24.0).max(30.0) - gap,
                "alto de menú",
            );
            assert!(
                layout.menu.height() >= 30.0 - gap - TOL,
                "el menú nunca baja de 30 pt (menos el hueco) en {w}x{h}"
            );
            close(
                layout.hierarchy.width(),
                w * 13.0 / 80.0 - gap,
                "ancho de Jerarquía (13/80)",
            );
            close(
                layout.components.width(),
                w * 3.0 / 16.0 - gap,
                "ancho de Componentes (3/16)",
            );
            close(
                layout.explorer.height(),
                h * 11.0 / 40.0 - gap,
                "alto del Explorador (11/40)",
            );
            close(
                layout.viewport.width(),
                w * 13.0 / 20.0 - gap,
                "ancho del Viewport (el resto: 13/20)",
            );
            let raw_menu = (h / 24.0).max(30.0);
            let raw_explorer = (h * 11.0 / 40.0).min(h - raw_menu);
            close(
                layout.viewport.height(),
                h - raw_menu - raw_explorer - STATUS_HEIGHT - gap,
                "alto del Viewport (lo que queda)",
            );
            close(
                layout.status.width(),
                w - gap,
                "la barra de estado cubre todo el ancho",
            );
            close(
                layout.menu.width(),
                w - gap,
                "la barra de menú cubre todo el ancho",
            );
            close(
                layout.explorer.width(),
                w * 13.0 / 20.0 - gap,
                "el Explorador va solo bajo el Viewport",
            );
        }
    }

    #[test]
    fn panels_are_separated_by_a_uniform_gap_without_overlaps() {
        for (w, h) in [(1200.0, 720.0), (1600.0, 900.0), (1234.0, 789.0)] {
            let layout = panel_layout(egui::vec2(w, h));
            let rects = [
                layout.menu,
                layout.hierarchy,
                layout.components,
                layout.explorer,
                layout.viewport,
                layout.status,
            ];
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
            // Expandidos media separación por lado, los paneles cubren la
            // ventana entera: el hueco entre ellos es uniforme.
            let area: f32 = rects
                .iter()
                .map(|rect| (rect.width() + PANEL_GAP) * (rect.height() + PANEL_GAP))
                .sum();
            assert!(
                (area - w * h).abs() <= 2.0 * (w + h),
                "{w}x{h}: suma de áreas expandidas {area} vs ventana {}",
                w * h
            );
            // Bordes exteriores a media separación del borde de la ventana.
            close(
                layout.menu.left(),
                PANEL_GAP / 2.0,
                "margen izquierdo del menú",
            );
            close(
                layout.menu.top(),
                PANEL_GAP / 2.0,
                "margen superior del menú",
            );
            close(
                layout.hierarchy.bottom(),
                h - STATUS_HEIGHT - PANEL_GAP / 2.0,
                "margen inferior de Jerarquía (sobre la barra)",
            );
            close(
                layout.components.right(),
                w - PANEL_GAP / 2.0,
                "margen derecho de Componentes",
            );
            close(
                layout.explorer.bottom(),
                h - STATUS_HEIGHT - PANEL_GAP / 2.0,
                "margen inferior del Explorador (sobre la barra)",
            );
            close(
                layout.status.bottom(),
                h - PANEL_GAP / 2.0,
                "margen inferior de la barra de estado",
            );
            // Entre vecinos: una separación entera.
            close(
                layout.viewport.top() - layout.menu.bottom(),
                PANEL_GAP,
                "hueco menú/Viewport",
            );
            close(
                layout.viewport.left() - layout.hierarchy.right(),
                PANEL_GAP,
                "hueco Jerarquía/Viewport",
            );
            close(
                layout.components.left() - layout.viewport.right(),
                PANEL_GAP,
                "hueco Viewport/Componentes",
            );
            close(
                layout.explorer.top() - layout.viewport.bottom(),
                PANEL_GAP,
                "hueco Viewport/Explorador",
            );
        }
    }
}
