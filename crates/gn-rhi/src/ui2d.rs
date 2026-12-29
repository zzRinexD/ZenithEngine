//! UI 2D: atlas de glifos e imágenes, layout de texto y vértices de quads.
//!
//! Todo lo que puede probarse sin GPU vive aquí: el atlas es una imagen RGBA
//! en RAM (los glifos guardan su cobertura en alfa y las imágenes su color),
//! el layout de texto es puro y los vértices salen en NDC listos para el
//! pipeline `ui2d.wgsl`. El renderer sube el atlas y los vértices a VRAM.

use std::collections::HashMap;

use crate::ui3d_pipeline::{Ui3dItem, Ui3dVertex, UiPlaneKind};
use ab_glyph::{Font, FontVec, PxScale, ScaleFont, point};
use gn_math::{Mat3, Vec2, Vec3};

/// Unidades de diseño por metro en UI diegética 3D (100 px = 1 m).
pub const UI3D_UNITS_PER_METER: f32 = 100.0;

/// Lado del atlas de UI en texels (RGBA8: 4096² = 64 MiB; 1024² = 4 MiB).
pub const UI_ATLAS_SIZE: u32 = 1024;

/// Alineación del texto dentro del rectángulo de la UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UiTextAlignment {
    #[default]
    Left,
    Center,
    Right,
}

/// Un elemento 2D de UI listo para dibujar: geometría de `Transform2D` +
/// `GlobalTransform2D` y propiedades visuales declaradas en el script.
#[derive(Debug, Clone, PartialEq)]
pub struct UiItem {
    /// Centro del rectángulo en píxeles (origen arriba-izquierda).
    pub position: [f32; 2],
    /// Tamaño completo del rectángulo.
    pub size: [f32; 2],
    /// Rotación en grados sobre la normal del plano.
    pub rotation: f32,
    /// Capa macro: mayor se dibuja encima.
    pub layer: u32,
    /// Orden dentro de la capa (índice jerárquico de dibujo).
    pub order: u32,
    /// Rectángulo de recorte heredado de un padre con `clip_children`, en
    /// píxeles de la vista: `[min_x, min_y, max_x, max_y]` (mismo espacio que
    /// `position`). `None` = sin recorte (D134).
    pub clip_rect: Option<[f32; 4]>,
    pub background_color: [f32; 4],
    pub border_color: [f32; 4],
    pub border_width: f32,
    pub corner_radius: f32,
    /// Clave de una textura subida con `Renderer::upload_ui_texture`.
    pub texture: Option<String>,
    pub tint_color: [f32; 4],
    pub text: String,
    pub font_size: f32,
    pub color: [f32; 4],
    pub alignment: UiTextAlignment,
    /// ¿Se dibuja? (los invisibles ni siquiera generan vértices)
    pub visible: bool,
}

impl Default for UiItem {
    fn default() -> Self {
        Self {
            position: [0.0; 2],
            size: [100.0, 40.0],
            rotation: 0.0,
            layer: 1,
            order: 0,
            clip_rect: None,
            background_color: [0.0; 4],
            border_color: [0.0; 4],
            border_width: 0.0,
            corner_radius: 0.0,
            texture: None,
            tint_color: [1.0; 4],
            text: String::new(),
            font_size: 18.0,
            color: [1.0; 4],
            alignment: UiTextAlignment::Left,
            visible: true,
        }
    }
}

impl UiItem {
    /// Clave de orden de dibujo: capa ascendente y, a igual capa, orden
    /// jerárquico (el último se dibuja encima).
    pub fn sort_key(&self) -> (u32, u32) {
        (self.layer, self.order)
    }
}
/// arriba-izquierda. Sirve como destino de la proyección del lienzo virtual.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GameArea {
    pub min_x: f32,
    pub min_y: f32,
    pub width: f32,
    pub height: f32,
}

impl From<(f32, f32, f32, f32)> for GameArea {
    fn from(value: (f32, f32, f32, f32)) -> Self {
        Self {
            min_x: value.0,
            min_y: value.1,
            width: value.2,
            height: value.3,
        }
    }
}

/// Proyección del lienzo virtual fijo (1000.0 x 1000.0) de UI incidental
/// hacia el área de juego en pantalla.
pub trait ProjectVirtualUi {
    fn project_virtual(self, game_area: GameArea) -> Self;
}

impl ProjectVirtualUi for UiItem {
    fn project_virtual(mut self, game_area: GameArea) -> Self {
        let sx = game_area.width / 1000.0;
        let sy = game_area.height / 1000.0;
        self.position[0] = game_area.min_x + self.position[0] * sx;
        self.position[1] = game_area.min_y + self.position[1] * sy;
        self.size[0] *= sx;
        self.size[1] *= sy;
        let scale = game_area.height / 1000.0;
        self.font_size *= scale;
        self.border_width *= scale;
        self.corner_radius *= scale;
        if let Some(clip) = self.clip_rect {
            self.clip_rect = Some([
                game_area.min_x + clip[0] * sx,
                game_area.min_y + clip[1] * sy,
                game_area.min_x + clip[2] * sx,
                game_area.min_y + clip[3] * sy,
            ]);
        }
        self
    }
}

pub fn project_virtual_ui_to_screen<T: ProjectVirtualUi>(
    item: T,
    game_area: impl Into<GameArea>,
) -> T {
    let area = game_area.into();
    if area.width == 0.0 || area.height == 0.0 {
        return item;
    }
    item.project_virtual(area)
}

/// Ordena los elementos por capa y orden jerárquico, descartando los
/// invisibles. Función pura (el renderer la aplica antes de generar
/// vértices).
pub fn sorted_visible(items: &[UiItem]) -> Vec<&UiItem> {
    let mut items: Vec<&UiItem> = items.iter().filter(|item| item.visible).collect();
    items.sort_by_key(|item| item.sort_key());
    items
}

/// Gira `point` alrededor del origen `degrees` (misma convención que el
/// hit-test 2D de `gn-scene`: Y hacia abajo).
pub fn rotate_point(point: Vec2, degrees: f32) -> Vec2 {
    let (sin, cos) = degrees.to_radians().sin_cos();
    Vec2::new(cos * point.x - sin * point.y, sin * point.x + cos * point.y)
}

/// X local donde empieza el texto según la alineación.
pub fn text_start_x(alignment: UiTextAlignment, half_width: f32, total_width: f32) -> f32 {
    match alignment {
        UiTextAlignment::Left => -half_width,
        UiTextAlignment::Center => -total_width * 0.5,
        UiTextAlignment::Right => half_width - total_width,
    }
}

/// Desplazamiento vertical (Y hacia abajo) del origen de la línea para que su
/// caja de fuente quede centrada en el rectángulo. `ascent` es la altura por
/// encima de la línea de base (positiva) y `descent` la profundidad por
/// debajo (negativa en ab_glyph): la caja mide `ascent - descent` y su centro
/// queda en `offset + (ascent - descent) / 2 = 0`. Los glifos se rasterizan
/// con origen en `(0, ascent)` desde el origen de la línea, así que `offset`
/// es directamente el desplazamiento de la parte superior de la línea.
pub fn text_vertical_offset(ascent: f32, descent: f32) -> f32 {
    -(ascent - descent) * 0.5
}

/// Posición inicial del cursor para cada carácter de una línea: siempre se
/// suma el avance métrico, también en glifos sin bitmap como el espacio ' '
/// (su caja mide 0 pero su avance es positivo).
pub fn pen_positions(advances: &[f32]) -> Vec<f32> {
    let mut positions = Vec::with_capacity(advances.len());
    let mut pen = 0.0;
    for advance in advances {
        positions.push(pen);
        pen += advance;
    }
    positions
}

/// Vértice de UI (formato del `ui2d.wgsl`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct UiVertex {
    /// Posición en NDC.
    pub position: [f32; 2],
    pub uv: [f32; 2],
    pub color: [f32; 4],
    pub border_color: [f32; 4],
    /// Posición local centrada (para el SDF).
    pub local: [f32; 2],
    pub half_size: [f32; 2],
    pub corner_radius: f32,
    pub border_width: f32,
    /// 0 = color sólido; 1 = muestrear el atlas (glifo o imagen).
    pub mode: f32,
}

/// Vértices por quad (dos triángulos).
pub const UI_VERTICES_PER_QUAD: usize = 6;

/// Rectángulo dentro del atlas.
#[derive(Debug, Clone, Copy, PartialEq)]
struct AtlasRect {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

impl AtlasRect {
    fn uv(self, size: u32) -> [f32; 4] {
        let scale = 1.0 / size as f32;
        [
            self.x as f32 * scale,
            self.y as f32 * scale,
            (self.x + self.width) as f32 * scale,
            (self.y + self.height) as f32 * scale,
        ]
    }
}

/// Glifo rasterizado: rect en el atlas y métricas para colocarlo.
#[derive(Debug, Clone, Copy, PartialEq)]
struct GlyphEntry {
    rect: AtlasRect,
    /// Avance horizontal del glifo.
    advance: f32,
    /// Desplazamiento del bitmap respecto al origen del texto (Y hacia abajo).
    bearing: [f32; 2],
}

/// Atlas de UI en RAM más la caché de glifos e imágenes.
pub struct UiAtlas {
    size: u32,
    pixels: Vec<u8>,
    /// ¿Hay cambios sin subir a VRAM?
    dirty: bool,
    /// Empaquetado por estantes: x actual, y del estante y alto del estante.
    shelf: (u32, u32, u32),
    glyphs: HashMap<(char, u32), Option<GlyphEntry>>,
    images: HashMap<String, Option<AtlasRect>>,
    font: Option<FontVec>,
    font_warned: bool,
    full_warned: bool,
}

impl Default for UiAtlas {
    fn default() -> Self {
        Self::new()
    }
}

impl UiAtlas {
    /// Atlas vacío con la fuente del sistema cargada si existe.
    pub fn new() -> Self {
        let font = system_font_bytes().and_then(|bytes| FontVec::try_from_vec(bytes).ok());
        Self {
            size: UI_ATLAS_SIZE,
            pixels: vec![0; (UI_ATLAS_SIZE * UI_ATLAS_SIZE * 4) as usize],
            dirty: true,
            shelf: (0, 0, 0),
            glyphs: HashMap::new(),
            images: HashMap::new(),
            font,
            font_warned: false,
            full_warned: false,
        }
    }

    /// Atlas de prueba sin fuente del sistema (solo quads sólidos).
    pub fn without_font() -> Self {
        Self {
            font: None,
            ..Self::new()
        }
    }

    /// Píxeles RGBA del atlas y si cambiaron desde la última subida.
    pub fn take_pixels(&mut self) -> (&[u8], bool) {
        let dirty = std::mem::take(&mut self.dirty);
        (&self.pixels, dirty)
    }

    /// Copia los píxeles solo si hay cambios pendientes (subida a VRAM).
    pub fn dirty_pixels(&mut self) -> Option<Vec<u8>> {
        if !self.dirty {
            return None;
        }
        self.dirty = false;
        Some(self.pixels.clone())
    }

    pub fn size(&self) -> u32 {
        self.size
    }

    /// Copia una imagen RGBA al atlas (una vez por clave) y devuelve su rect.
    pub fn add_image(&mut self, key: &str, width: u32, height: u32, rgba: &[u8]) -> bool {
        if let Some(existing) = self.images.get(key) {
            return existing.is_some();
        }
        let Some(rect) = self.allocate(width, height) else {
            self.images.insert(key.to_string(), None);
            return false;
        };
        for row in 0..height {
            let src = ((row * width) * 4) as usize;
            let dst = (((rect.y + row) * self.size + rect.x) * 4) as usize;
            let len = (width * 4) as usize;
            if src + len <= rgba.len() {
                self.pixels[dst..dst + len].copy_from_slice(&rgba[src..src + len]);
            }
        }
        self.images.insert(key.to_string(), Some(rect));
        self.dirty = true;
        true
    }

    /// ¿La imagen ya está en el atlas (subida o fallida)?
    pub fn has_image(&self, key: &str) -> bool {
        self.images.contains_key(key)
    }

    /// Reserva `width` x `height` en el atlas por estantes.
    fn allocate(&mut self, width: u32, height: u32) -> Option<AtlasRect> {
        if width == 0 || height == 0 || width > self.size || height > self.size {
            return None;
        }
        if self.shelf.0 + width > self.size {
            self.shelf.1 += self.shelf.2;
            self.shelf.0 = 0;
            self.shelf.2 = 0;
        }
        if self.shelf.1 + height > self.size {
            if !self.full_warned {
                self.full_warned = true;
                gn_log::warn!("ui2d: atlas lleno; se omiten glifos e imágenes nuevos");
            }
            return None;
        }
        let rect = AtlasRect {
            x: self.shelf.0,
            y: self.shelf.1,
            width,
            height,
        };
        self.shelf.0 += width;
        self.shelf.2 = self.shelf.2.max(height);
        Some(rect)
    }

    /// Glifo rasterizado a `px` de alto (con caché). `None` si no hay fuente
    /// o el atlas está lleno.
    fn glyph(&mut self, character: char, px: u32) -> Option<GlyphEntry> {
        let key = (character, px);
        if let Some(entry) = self.glyphs.get(&key) {
            return *entry;
        }
        let entry = self.rasterize_glyph(character, px);
        self.glyphs.insert(key, entry);
        entry
    }

    fn rasterize_glyph(&mut self, character: char, px: u32) -> Option<GlyphEntry> {
        let Some(font) = &self.font else {
            if !self.font_warned {
                self.font_warned = true;
                gn_log::warn!("ui2d: sin fuente TTF del sistema; no se dibuja texto");
            }
            return None;
        };
        let scale = PxScale::from(px as f32);
        let scaled = font.as_scaled(scale);
        let glyph_id = font.glyph_id(character);
        let advance = scaled.h_advance(glyph_id);
        let glyph = glyph_id.with_scale_and_position(scale, point(0.0, scaled.ascent()));
        // El espacio (y otros glifos sin contorno) no tiene bitmap, pero sí
        // avance: se devuelve una entrada vacía para no perderlo.
        let Some(outlined) = font.outline_glyph(glyph) else {
            return Some(GlyphEntry {
                rect: AtlasRect {
                    x: 0,
                    y: 0,
                    width: 0,
                    height: 0,
                },
                advance,
                bearing: [0.0, 0.0],
            });
        };
        let bounds = outlined.px_bounds();
        let width = bounds.width().ceil() as u32;
        let height = bounds.height().ceil() as u32;
        let bearing = [bounds.min.x, bounds.min.y];
        if width == 0 || height == 0 {
            return Some(GlyphEntry {
                rect: AtlasRect {
                    x: 0,
                    y: 0,
                    width: 0,
                    height: 0,
                },
                advance,
                bearing,
            });
        }
        let rect = self.allocate(width, height)?;
        outlined.draw(|x, y, coverage| {
            let px_x = rect.x + x;
            let px_y = rect.y + y;
            if px_x < self.size && px_y < self.size {
                let index = ((px_y * self.size + px_x) * 4) as usize;
                self.pixels[index] = 255;
                self.pixels[index + 1] = 255;
                self.pixels[index + 2] = 255;
                self.pixels[index + 3] = (coverage * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        });
        self.dirty = true;
        Some(GlyphEntry {
            rect,
            advance,
            bearing,
        })
    }

    /// Genera todos los vértices 3D del frame para la UI diegética: fondos,
    /// imágenes y glifos, proyectados sobre el plano del rectángulo y
    /// recortados jerárquicamente. `items` vienen en cualquier orden; se
    /// ordenan por `(layer, order)` y los invisibles se descartan.
    pub fn build_3d_vertices(&mut self, items: &[Ui3dItem]) -> Vec<Ui3dVertex> {
        let mut items: Vec<&Ui3dItem> = items.iter().filter(|item| item.visible).collect();
        items.sort_by_key(|item| (item.layer, item.order));
        let mut vertices = Vec::new();
        for item in items {
            self.push_item_3d(&mut vertices, item);
        }
        vertices
    }

    fn push_item_3d(&mut self, out: &mut Vec<Ui3dVertex>, item: &Ui3dItem) {
        let size = Vec2::new(item.size[0].max(0.0), item.size[1].max(0.0));
        if size.x <= 0.0 || size.y <= 0.0 {
            return;
        }
        let half = size * 0.5;
        let top_left = Vec2::from(item.position);
        let center = top_left + rotate_point(half, item.rotation);
        let plane = item.plane;
        let anchor = item.anchor;
        let basis = item.basis;
        let clip = item.clip_rect;
        let image = item
            .texture
            .as_deref()
            .and_then(|key| self.images.get(key))
            .and_then(|rect| *rect);
        let uv = image.map(|rect| rect.uv(self.size));
        if image.is_some() {
            // Si hay imagen y color de fondo opaco, primero el fondo sólido
            // (con su radio y borde) y encima la imagen teñida: un PNG con
            // transparencia deja de verse translúcido contra la escena.
            if item.background_color[3] > 0.0 {
                push_quad_3d(
                    out,
                    center,
                    half,
                    item.rotation,
                    item.background_color,
                    item.border_color,
                    item.corner_radius / UI3D_UNITS_PER_METER,
                    item.border_width / UI3D_UNITS_PER_METER,
                    None,
                    0.0,
                    plane,
                    anchor,
                    basis,
                    clip,
                    0.0,
                );
            }
            push_quad_3d(
                out,
                center,
                half,
                item.rotation,
                item.tint_color,
                item.border_color,
                item.corner_radius / 100.0,
                item.border_width / 100.0,
                uv,
                1.0,
                plane,
                anchor,
                basis,
                clip,
                1.0,
            );
        } else {
            push_quad_3d(
                out,
                center,
                half,
                item.rotation,
                item.background_color,
                item.border_color,
                item.corner_radius / 100.0,
                item.border_width / 100.0,
                None,
                0.0,
                plane,
                anchor,
                basis,
                clip,
                0.0,
            );
        }
        if item.text.is_empty() {
            return;
        }
        self.push_text_3d(out, item, center, half, plane, anchor, basis, clip);
    }

    fn push_text_3d(
        &mut self,
        out: &mut Vec<Ui3dVertex>,
        item: &Ui3dItem,
        center: Vec2,
        half: Vec2,
        plane: UiPlaneKind,
        anchor: [f32; 3],
        basis: Mat3,
        clip: Option<([f32; 2], [f32; 2])>,
    ) {
        // Rasterizado a alta resolución para texto 3D nítido.
        let px_atlas = ((item.font_size * 3.0).max(48.0)) as u32;
        let design_font = item.font_size / UI3D_UNITS_PER_METER;
        let scale = if px_atlas > 0 {
            design_font / px_atlas as f32
        } else {
            1.0
        };
        let px = px_atlas.max(1);
        let Some((total, advances, ascent, descent)) = self.text_metrics(&item.text, px) else {
            return;
        };
        let total = total * scale;
        let advances: Vec<f32> = advances.iter().map(|a| a * scale).collect();
        let ascent = ascent * scale;
        let descent = descent * scale;
        let baseline = text_vertical_offset(ascent, descent);
        let start = text_start_x(
            match item.alignment {
                UiTextAlignment::Left => UiTextAlignment::Left,
                UiTextAlignment::Center => UiTextAlignment::Center,
                UiTextAlignment::Right => UiTextAlignment::Right,
            },
            half.x,
            total,
        );
        let positions = pen_positions(&advances);
        for (character, pen) in item.text.chars().zip(positions) {
            let Some(glyph) = self.glyph(character, px) else {
                continue;
            };
            if glyph.rect.width > 0 && glyph.rect.height > 0 {
                let min = Vec2::new(
                    (start + pen + glyph.bearing[0] * scale),
                    (baseline + glyph.bearing[1] * scale),
                );
                let glyph_half = Vec2::new(
                    glyph.rect.width as f32 * scale * 0.5,
                    glyph.rect.height as f32 * scale * 0.5,
                );
                // Invertir eje Y local para mundo 3D (+Y arriba).
                let glyph_center = Vec2::new(min.x + glyph_half.x, -(min.y + glyph_half.y));
                let rotated_center = center + rotate_point(glyph_center, item.rotation);
                eprintln!(
                    "rotated_center.y={} glyph_half.y={}",
                    rotated_center.y, glyph_half.y
                );
                let glyph_half_size = glyph_half;
                let uv = glyph.rect.uv(self.size);
                push_quad_3d(
                    out,
                    rotated_center,
                    glyph_half_size,
                    item.rotation,
                    item.color,
                    [0.0; 4],
                    0.0,
                    0.0,
                    Some(uv),
                    1.0,
                    plane,
                    anchor,
                    basis,
                    clip,
                    2.0,
                );
            }
        }
    }

    /// Genera todos los vértices del frame: fondo de cada elemento y texto.
    /// `width`/`height` son el tamaño de la vista en píxeles (NDC).
    pub fn build_vertices(&mut self, items: &[UiItem], width: u32, height: u32) -> Vec<UiVertex> {
        let mut vertices = Vec::new();
        if width == 0 || height == 0 {
            return vertices;
        }
        for item in sorted_visible(items) {
            self.push_item(&mut vertices, item, width, height);
        }
        vertices
    }

    fn push_item(&mut self, out: &mut Vec<UiVertex>, item: &UiItem, width: u32, height: u32) {
        let half = Vec2::new(item.size[0].max(0.0) * 0.5, item.size[1].max(0.0) * 0.5);
        let center = Vec2::from(item.position);
        let clip = item.clip_rect;
        // Fondo (o imagen del atlas).
        let image = item
            .texture
            .as_deref()
            .and_then(|key| self.images.get(key))
            .and_then(|rect| *rect);
        match image {
            Some(rect) => {
                // Si hay imagen y color de fondo opaco, primero el fondo
                // sólido (con su radio y borde) y encima la imagen teñida:
                // un PNG con transparencia deja de verse translúcido contra
                // la escena.
                if item.background_color[3] > 0.0 {
                    push_quad(
                        out,
                        center,
                        half,
                        item.rotation,
                        item.background_color,
                        item.border_color,
                        item.corner_radius,
                        item.border_width,
                        None,
                        0.0,
                        clip,
                        width,
                        height,
                    );
                }
                let uv = rect.uv(self.size);
                push_quad(
                    out,
                    center,
                    half,
                    item.rotation,
                    item.tint_color,
                    item.border_color,
                    item.corner_radius,
                    item.border_width,
                    Some(uv),
                    1.0,
                    clip,
                    width,
                    height,
                );
            }
            None => push_quad(
                out,
                center,
                half,
                item.rotation,
                item.background_color,
                item.border_color,
                item.corner_radius,
                item.border_width,
                None,
                0.0,
                clip,
                width,
                height,
            ),
        }
        if item.text.is_empty() {
            return;
        }
        self.push_text(out, item, center, half, width, height);
    }

    fn push_text(
        &mut self,
        out: &mut Vec<UiVertex>,
        item: &UiItem,
        center: Vec2,
        half: Vec2,
        width: u32,
        height: u32,
    ) {
        let px = item.font_size.round().max(1.0) as u32;
        // Métricas con la fuente real, en un préstamo corto: después el atlas
        // se presta mutable para rasterizar cada glifo.
        let Some((total, advances, ascent, descent)) = self.text_metrics(&item.text, px) else {
            return;
        };
        // Línea centrada geométricamente: la caja de la fuente (ascent hasta
        // descent, con descent negativa) queda simétrica respecto al centro
        // del rectángulo (Y hacia abajo).
        let baseline = text_vertical_offset(ascent, descent);
        let start = text_start_x(item.alignment, half.x, total);
        // El cursor suma siempre el avance métrico: el espacio ' ' no tiene
        // bitmap pero sí avance, y debe separar palabras.
        let positions = pen_positions(&advances);
        for (character, pen) in item.text.chars().zip(positions) {
            let Some(glyph) = self.glyph(character, px) else {
                continue;
            };
            if glyph.rect.width > 0 && glyph.rect.height > 0 {
                let min = Vec2::new(start + pen + glyph.bearing[0], baseline + glyph.bearing[1]);
                let glyph_half = Vec2::new(
                    glyph.rect.width as f32 * 0.5,
                    glyph.rect.height as f32 * 0.5,
                );
                let glyph_center = min + glyph_half;
                // Los bitmaps de ab_glyph ya están en orientación de pantalla
                // (fila 0 = arriba), como Vulkan muestrea la textura.
                let uv = glyph.rect.uv(self.size);
                push_quad(
                    out,
                    center + rotate_point(glyph_center, item.rotation),
                    glyph_half + Vec2::new(0.5, 0.5),
                    item.rotation,
                    item.color,
                    [0.0; 4],
                    0.0,
                    0.0,
                    Some(uv),
                    1.0,
                    item.clip_rect,
                    width,
                    height,
                );
            }
        }
    }

    /// Avance total, avances por carácter y métricas verticales de una línea.
    fn text_metrics(&self, text: &str, px: u32) -> Option<(f32, Vec<f32>, f32, f32)> {
        let font = self.font.as_ref()?;
        let scaled = font.as_scaled(PxScale::from(px as f32));
        let advances: Vec<f32> = text
            .chars()
            .map(|character| scaled.h_advance(font.glyph_id(character)))
            .collect();
        Some((
            advances.iter().sum(),
            advances,
            scaled.ascent(),
            scaled.descent(),
        ))
    }
}

/// Vértice de trabajo 2D: posición en píxeles de pantalla, posición local en
/// el quad (para el SDF) y UV en el atlas.
type Quad2dVertex = (Vec2, Vec2, [f32; 2]);

/// Añade un quad en NDC (dos triángulos o abanico tras recortar). `clip` es
/// `[min_x, min_y, max_x, max_y]` en píxeles de la vista (mismo espacio que
/// `center`): el polígono y el texto se recortan contra ese AABB (D134). Si
/// el quad queda fuera no emite vértices.
#[allow(clippy::too_many_arguments)]
fn push_quad(
    out: &mut Vec<UiVertex>,
    center: Vec2,
    half: Vec2,
    rotation: f32,
    color: [f32; 4],
    border_color: [f32; 4],
    corner_radius: f32,
    border_width: f32,
    uv: Option<[f32; 4]>,
    mode: f32,
    clip: Option<[f32; 4]>,
    width: u32,
    height: u32,
) {
    let corners = [
        (-1.0f32, -1.0f32, 0.0f32, 0.0f32),
        (1.0, -1.0, 1.0, 0.0),
        (1.0, 1.0, 1.0, 1.0),
        (-1.0, 1.0, 0.0, 1.0),
    ];
    let uv = uv.unwrap_or([0.0, 0.0, 1.0, 1.0]);
    let mut poly: Vec<Quad2dVertex> = corners
        .iter()
        .map(|&(x, y, u, v)| {
            let local = Vec2::new(x * half.x, y * half.y);
            let world = center + rotate_point(local, rotation);
            let uv_point = [uv[0] + (uv[2] - uv[0]) * u, uv[1] + (uv[3] - uv[1]) * v];
            (world, local, uv_point)
        })
        .collect();
    if let Some([min_x, min_y, max_x, max_y]) = clip {
        // left, right, arriba (y >= min_y), abajo (y <= max_y).
        poly = clip_quad_2d_edge(&poly, 0, min_x, true);
        poly = clip_quad_2d_edge(&poly, 0, max_x, false);
        poly = clip_quad_2d_edge(&poly, 1, min_y, true);
        poly = clip_quad_2d_edge(&poly, 1, max_y, false);
    }
    if poly.len() < 3 {
        return;
    }
    for index in 1..poly.len() - 1 {
        for vertex in [poly[0], poly[index], poly[index + 1]] {
            out.push(UiVertex {
                position: to_ndc(vertex.0, width, height),
                uv: vertex.2,
                color,
                border_color,
                local: vertex.1.to_array(),
                half_size: half.to_array(),
                corner_radius,
                border_width,
                mode,
            });
        }
    }
}

/// Recorta un polígono 2D contra un lado del AABB (`axis` 0 = x, 1 = y).
/// `keep_greater` indica si el interior es coordenada >= `boundary`.
fn clip_quad_2d_edge(
    poly: &[Quad2dVertex],
    axis: usize,
    boundary: f32,
    keep_greater: bool,
) -> Vec<Quad2dVertex> {
    if poly.is_empty() {
        return Vec::new();
    }
    let coordinate = |vertex: &Quad2dVertex| {
        if axis == 0 { vertex.0.x } else { vertex.0.y }
    };
    let inside = |vertex: &Quad2dVertex| {
        let value = coordinate(vertex);
        if keep_greater {
            value >= boundary
        } else {
            value <= boundary
        }
    };
    let mut out = Vec::with_capacity(poly.len() + 1);
    let count = poly.len();
    for index in 0..count {
        let a = &poly[index];
        let b = &poly[(index + 1) % count];
        let a_in = inside(a);
        let b_in = inside(b);
        if a_in && b_in {
            out.push(*b);
        } else if a_in != b_in {
            let a_coord = coordinate(a);
            let b_coord = coordinate(b);
            let delta = b_coord - a_coord;
            let t = if delta.abs() > f32::EPSILON {
                ((boundary - a_coord) / delta).clamp(0.0, 1.0)
            } else {
                0.0
            };
            out.push(interp_quad_2d(a, b, t));
            if !a_in {
                out.push(*b);
            }
        }
    }
    out
}

fn interp_quad_2d(a: &Quad2dVertex, b: &Quad2dVertex, t: f32) -> Quad2dVertex {
    (
        a.0 + (b.0 - a.0) * t,
        a.1 + (b.1 - a.1) * t,
        [
            a.2[0] + (b.2[0] - a.2[0]) * t,
            a.2[1] + (b.2[1] - a.2[1]) * t,
        ],
    )
}

/// Añade un quad 3D diegético sobre un plano XY/XZ/ZY, con recorte
/// jerárquico opcional en coordenadas del plano (D134). Genera entre 0 y 6
/// vértices por quad (triangulación abanico tras recortar el rectángulo
/// contra el AABB de recorte).
#[allow(clippy::too_many_arguments)]
fn push_quad_3d(
    out: &mut Vec<Ui3dVertex>,
    center: Vec2,
    half: Vec2,
    rotation: f32,
    color: [f32; 4],
    border_color: [f32; 4],
    corner_radius: f32,
    border_width: f32,
    uv: Option<[f32; 4]>,
    mode: f32,
    plane: UiPlaneKind,
    anchor: [f32; 3],
    basis: Mat3,
    clip: Option<([f32; 2], [f32; 2])>,
    depth_bias: f32,
) {
    let (u_axis, v_axis) = match plane {
        UiPlaneKind::Xy => (Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0)),
        UiPlaneKind::Xz => (Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0)),
        UiPlaneKind::Zy => (Vec3::new(0.0, 0.0, 1.0), Vec3::new(0.0, 1.0, 0.0)),
    };
    let u_world = basis * u_axis;
    let v_world = basis * v_axis;
    let normal = u_world.cross(v_world).normalize_or_zero();
    let normal_offset = normal * (depth_bias * 0.0005);
    let to_world = |p: Vec2| -> [f32; 3] {
        let world = basis * (u_axis * p.x + v_axis * p.y);
        [
            anchor[0] + world.x + normal_offset.x,
            anchor[1] + world.y + normal_offset.y,
            anchor[2] + world.z + normal_offset.z,
        ]
    };
    let uv = uv.unwrap_or([0.0, 0.0, 1.0, 1.0]);
    // Esquinas en coordenadas del plano (sin rotar), relativas al centro.
    let corners_local = [
        (-1.0f32, -1.0f32, 0.0f32, 0.0f32),
        (1.0, -1.0, 1.0, 0.0),
        (1.0, 1.0, 1.0, 1.0),
        (-1.0, 1.0, 0.0, 1.0),
    ];
    let mut poly: Vec<(Vec2, Vec2, [f32; 2])> = corners_local
        .iter()
        .map(|&(sx, sy, u, v)| {
            let local = Vec2::new(sx * half.x, -sy * half.y);
            let plane_point = center + rotate_point(local, rotation);
            let uv_pt = [uv[0] + (uv[2] - uv[0]) * u, uv[1] + (uv[3] - uv[1]) * v];
            (plane_point, local, uv_pt)
        })
        .collect();

    // Recorte jerárquico contra el AABB (si existe).
    if let Some((min_arr, max_arr)) = clip {
        let min = Vec2::from(min_arr);
        let max = Vec2::from(max_arr);
        let mut result = poly.clone();
        // left
        result = clip_edge_3d(&result, |p| p.0.x >= min.x, min.x, true);
        // right
        result = clip_edge_3d(&result, |p| p.0.x <= max.x, max.x, false);
        // top (v >= min.y)
        result = clip_edge_3d_y(&result, |p| p.0.y >= min.y, min.y, true);
        // bottom (v <= max.y)
        result = clip_edge_3d_y(&result, |p| p.0.y <= max.y, max.y, false);
        poly = result;
    }

    if poly.len() < 3 {
        return;
    }
    // Abanico.
    for i in 1..poly.len() - 1 {
        for qv in [poly[0].clone(), poly[i].clone(), poly[i + 1].clone()] {
            out.push(Ui3dVertex {
                position: to_world(qv.0),
                uv: qv.2,
                color,
                border_color,
                local: qv.1.to_array(),
                half_size: half.to_array(),
                corner_radius,
                border_width,
                mode,
            });
        }
    }
}

fn clip_edge_3d(
    poly: &[(Vec2, Vec2, [f32; 2])],
    inside: impl Fn(&(Vec2, Vec2, [f32; 2])) -> bool,
    boundary: f32,
    left: bool,
) -> Vec<(Vec2, Vec2, [f32; 2])> {
    if poly.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let n = poly.len();
    for i in 0..n {
        let a = &poly[i];
        let b = &poly[(i + 1) % n];
        let a_in = inside(a);
        let b_in = inside(b);
        if a_in && b_in {
            out.push(b.clone());
        } else if a_in && !b_in {
            // interpolar en x = boundary
            let t = (boundary - a.0.x) / (b.0.x - a.0.x);
            out.push(interp_3d(a, b, t));
        } else if !a_in && b_in {
            let t = (boundary - a.0.x) / (b.0.x - a.0.x);
            out.push(interp_3d(a, b, t));
            out.push(b.clone());
        }
        let _ = left;
    }
    out
}

fn clip_edge_3d_y(
    poly: &[(Vec2, Vec2, [f32; 2])],
    inside: impl Fn(&(Vec2, Vec2, [f32; 2])) -> bool,
    boundary: f32,
    _top: bool,
) -> Vec<(Vec2, Vec2, [f32; 2])> {
    if poly.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let n = poly.len();
    for i in 0..n {
        let a = &poly[i];
        let b = &poly[(i + 1) % n];
        let a_in = inside(a);
        let b_in = inside(b);
        if a_in && b_in {
            out.push(b.clone());
        } else if a_in && !b_in {
            let t = (boundary - a.0.y) / (b.0.y - a.0.y);
            out.push(interp_3d(a, b, t));
        } else if !a_in && b_in {
            let t = (boundary - a.0.y) / (b.0.y - a.0.y);
            out.push(interp_3d(a, b, t));
            out.push(b.clone());
        }
    }
    out
}

fn interp_3d(
    a: &(Vec2, Vec2, [f32; 2]),
    b: &(Vec2, Vec2, [f32; 2]),
    t: f32,
) -> (Vec2, Vec2, [f32; 2]) {
    (
        a.0 + (b.0 - a.0) * t,
        a.1 + (b.1 - a.1) * t,
        [
            a.2[0] + (b.2[0] - a.2[0]) * t,
            a.2[1] + (b.2[1] - a.2[1]) * t,
        ],
    )
}
/// la convención con la que el renderer dibuja (el mismo espacio que la
/// proyección 3D): la fila 0 de la vista queda en NDC y = +1.
pub fn to_ndc(point: Vec2, width: u32, height: u32) -> [f32; 2] {
    [
        2.0 * point.x / width as f32 - 1.0,
        1.0 - 2.0 * point.y / height as f32,
    ]
}

/// Bytes de los vértices (un `UiVertex` es POD).
pub fn ui_vertices_bytes(vertices: &[UiVertex]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(std::mem::size_of_val(vertices));
    for vertex in vertices {
        for value in vertex.position {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        for value in vertex.uv {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        for value in vertex.color {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        for value in vertex.border_color {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        for value in vertex.local {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        for value in vertex.half_size {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        for value in [vertex.corner_radius, vertex.border_width, vertex.mode] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
    }
    bytes
}

/// Fuente TTF del sistema: se prueba una lista corta de rutas habituales.
/// Si no hay ninguna, el texto se omite (aviso único) sin romper el render.
fn system_font_bytes() -> Option<Vec<u8>> {
    for path in [
        "C:/Windows/Fonts/segoeui.ttf",
        "C:/Windows/Fonts/arial.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
    ] {
        if let Ok(bytes) = std::fs::read(path) {
            return Some(bytes);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(layer: u32, order: u32) -> UiItem {
        UiItem {
            layer,
            order,
            ..Default::default()
        }
    }

    #[test]
    fn items_sort_by_layer_and_then_hierarchy_order() {
        let items = [item(2, 0), item(1, 5), item(1, 2), item(3, 0)];
        let sorted: Vec<(u32, u32)> = sorted_visible(&items)
            .into_iter()
            .map(|item| item.sort_key())
            .collect();
        assert_eq!(sorted, vec![(1, 2), (1, 5), (2, 0), (3, 0)]);
    }

    #[test]
    fn invisible_items_are_not_drawn() {
        let items = [UiItem {
            visible: false,
            ..item(9, 9)
        }];
        assert!(sorted_visible(&items).is_empty());
    }

    #[test]
    fn rotation_matches_the_hit_test_convention() {
        // 90 grados con Y hacia abajo: (1,0) -> (0,1).
        let rotated = rotate_point(Vec2::new(1.0, 0.0), 90.0);
        assert!((rotated.x - 0.0).abs() < 1e-5 && (rotated.y - 1.0).abs() < 1e-5);
    }

    #[test]
    fn text_start_x_respects_alignment() {
        assert_eq!(text_start_x(UiTextAlignment::Left, 50.0, 20.0), -50.0);
        assert_eq!(text_start_x(UiTextAlignment::Center, 50.0, 20.0), -10.0);
        assert_eq!(text_start_x(UiTextAlignment::Right, 50.0, 20.0), 30.0);
    }

    #[test]
    fn text_vertical_offset_centers_the_font_line_box() {
        let (ascent, descent) = (17.4_f32, -4.4_f32);
        let offset = text_vertical_offset(ascent, descent);
        let line_height = ascent - descent;
        assert!(
            (offset + line_height * 0.5).abs() < 1e-5,
            "la caja de la fuente queda centrada: {offset} vs {}",
            -line_height * 0.5
        );
        assert!(offset < 0.0, "la línea sube respecto al centro, no baja");
        assert_eq!(text_vertical_offset(0.0, 0.0), 0.0);
    }

    /// Con la fuente real embebida, un texto `alignment = center` pinta sus
    /// glifos con la caja de la fuente centrada en el centro geométrico del
    /// elemento (antes la fórmula vieja lo bajaba respecto al centro).
    #[test]
    fn centered_text_line_box_is_centered_on_the_item() {
        let mut atlas = UiAtlas::without_font();
        atlas.font = Some(
            FontVec::try_from_vec(
                include_bytes!("../../gn-editor/assets/fonts/Inter-Regular.ttf").to_vec(),
            )
            .expect("la fuente Inter embebida es un TTF válido"),
        );
        let px = 64u32;
        let center_y = 200.0_f32;
        let (ascent, descent) = {
            let font = atlas.font.as_ref().expect("fuente Inter");
            let scaled = font.as_scaled(PxScale::from(px as f32));
            (scaled.ascent(), scaled.descent())
        };
        assert!(
            ascent > 0.0 && descent < 0.0,
            "métricas normales: {ascent}, {descent}"
        );
        let line_top = center_y + text_vertical_offset(ascent, descent);
        let line_bottom = line_top + (ascent - descent);
        assert!(
            ((line_top + line_bottom) * 0.5 - center_y).abs() < 1e-4,
            "la caja de la fuente [{line_top}, {line_bottom}] está centrada en {center_y}"
        );

        let glyph = atlas.glyph('H', px).expect("glifo H de Inter");
        let vertices = atlas.build_vertices(
            &[UiItem {
                position: [200.0, center_y],
                size: [300.0, 120.0],
                text: "H".into(),
                font_size: px as f32,
                alignment: UiTextAlignment::Center,
                ..Default::default()
            }],
            400,
            400,
        );
        // Fondo (6 vértices) + glifo (6 vértices).
        assert_eq!(vertices.len(), UI_VERTICES_PER_QUAD * 2);
        let glyph_vertices = &vertices[UI_VERTICES_PER_QUAD..];
        let ys: Vec<f32> = glyph_vertices
            .iter()
            .map(|vertex| (1.0 - vertex.position[1]) * 0.5 * 400.0)
            .collect();
        let top = ys.iter().copied().fold(f32::MAX, f32::min);
        let bottom = ys.iter().copied().fold(f32::MIN, f32::max);
        // El quad cubre el bitmap con 0.5 px de margen por lado.
        let expected_top = line_top + glyph.bearing[1] - 0.5;
        let expected_bottom = line_top + glyph.bearing[1] + glyph.rect.height as f32 + 0.5;
        assert!(
            (top - expected_top).abs() < 1e-3 && (bottom - expected_bottom).abs() < 1e-3,
            "glifo en su caja de línea: [{top}, {bottom}] vs [{expected_top}, {expected_bottom}]"
        );
        // La fórmula anterior (media aritmética de ascent+descent) dejaba el
        // glifo claramente por debajo de la posición centrada.
        let old_top = center_y + (ascent + descent) * 0.5 + glyph.bearing[1] - 0.5;
        assert!(
            old_top > top + 5.0,
            "el glifo centrado sube respecto a la fórmula anterior: {top} vs {old_top}"
        );
    }

    /// El pase 3D diegético comparte el mismo centrado vertical del texto.
    #[test]
    fn centered_text_in_3d_uses_the_same_vertical_center() {
        let mut atlas = UiAtlas::without_font();
        atlas.font = Some(
            FontVec::try_from_vec(
                include_bytes!("../../gn-editor/assets/fonts/Inter-Regular.ttf").to_vec(),
            )
            .expect("la fuente Inter embebida es un TTF válido"),
        );
        let px = 48u32;
        let px_atlas = ((px as f32 * 3.0).max(48.0)) as u32;
        let scale = (px as f32 / UI3D_UNITS_PER_METER) / px_atlas as f32;
        let center_y = 100.0_f32;
        let item = Ui3dItem {
            position: [0.0, 40.0],
            size: [200.0, 120.0],
            text: "H".into(),
            font_size: px as f32,
            alignment: UiTextAlignment::Center,
            ..Default::default()
        };
        let glyph = atlas.glyph('H', px_atlas).expect("glifo H de Inter");
        let vertices = atlas.build_3d_vertices(&[item]);
        // Fondo (6) + glifo (6) en el plano XY con ancla cero.
        assert_eq!(vertices.len(), 6 * 2);
        let ys: Vec<f32> = vertices[6..]
            .iter()
            .map(|vertex| vertex.position[1])
            .collect();
        let top = ys.iter().copied().fold(f32::MIN, f32::max);
        let bottom = ys.iter().copied().fold(f32::MAX, f32::min);
        let (ascent, descent) = {
            let font = atlas.font.as_ref().expect("fuente Inter");
            let scaled = font.as_scaled(PxScale::from(px_atlas as f32));
            (scaled.ascent(), scaled.descent())
        };
        let expected_top =
            center_y - (text_vertical_offset(ascent, descent) + glyph.bearing[1]) * scale;
        let expected_bottom = expected_top - glyph.rect.height as f32 * scale;
        assert!(
            (top - expected_top).abs() < 1e-3 && (bottom - expected_bottom).abs() < 1e-3,
            "glifo 3D centrado: [{top}, {bottom}] vs [{expected_top}, {expected_bottom}]"
        );
    }

    /// El texto 3D queda desplazado hacia el frente respecto al fondo (sin Z-fighting).
    #[test]
    fn text_3d_is_offset_forward_from_background() {
        let mut atlas = UiAtlas::without_font();
        atlas.font = Some(
            FontVec::try_from_vec(
                include_bytes!("../../gn-editor/assets/fonts/Inter-Regular.ttf").to_vec(),
            )
            .expect("la fuente Inter embebida es un TTF válido"),
        );
        let item = Ui3dItem {
            position: [0.0, 0.0],
            size: [100.0, 50.0],
            text: "H".into(),
            font_size: 24.0,
            ..Default::default()
        };
        let vertices = atlas.build_3d_vertices(&[item]);
        // Fondo = primeros 6, texto = siguientes 6.
        assert!(vertices.len() >= 12);
        let bg_z: f32 = vertices[0].position[2];
        let txt_z: f32 = vertices[6].position[2];
        assert!(
            txt_z > bg_z,
            "texto debe estar por delante del fondo: bg_z={bg_z} txt_z={txt_z}"
        );
    }

    /// Un quad sólido son 6 vértices (2 triángulos) con sus posiciones en NDC
    /// y su espacio local para el SDF; sin fuente no hay glifos.
    #[test]
    fn solid_item_generates_one_quad_in_ndc() {
        let mut atlas = UiAtlas::without_font();
        let vertices = atlas.build_vertices(
            &[UiItem {
                position: [50.0, 25.0],
                size: [20.0, 10.0],
                background_color: [1.0, 0.0, 0.0, 1.0],
                border_width: 2.0,
                corner_radius: 3.0,
                ..Default::default()
            }],
            100,
            50,
        );
        assert_eq!(vertices.len(), UI_VERTICES_PER_QUAD);
        // (50,25) es el centro de la vista de 100x50: NDC (0,0).
        assert!(
            vertices
                .iter()
                .all(|vertex| vertex.position[0].abs().max(vertex.position[1].abs()) < 1.0)
        );
        let center_x: f32 = vertices
            .iter()
            .map(|vertex| vertex.position[0])
            .sum::<f32>()
            / 6.0;
        assert!(center_x.abs() < 1e-5);
        assert_eq!(vertices[0].corner_radius, 3.0);
        assert_eq!(vertices[0].border_width, 2.0);
        assert_eq!(vertices[0].mode, 0.0);
        assert_eq!(vertices[0].color, [1.0, 0.0, 0.0, 1.0]);
        // El espacio local cubre -half..+half.
        let min = vertices
            .iter()
            .map(|vertex| vertex.local[0])
            .fold(f32::MAX, f32::min);
        let max = vertices
            .iter()
            .map(|vertex| vertex.local[0])
            .fold(f32::MIN, f32::max);
        assert_eq!((min, max), (-10.0, 10.0));
    }

    #[test]
    fn ndc_maps_the_screen_corners_with_y_up() {
        // Origen arriba-izquierda de la vista -> NDC con Y hacia arriba.
        assert_eq!(to_ndc(Vec2::ZERO, 100, 50), [-1.0, 1.0]);
        assert_eq!(to_ndc(Vec2::new(100.0, 50.0), 100, 50), [1.0, -1.0]);
        assert_eq!(to_ndc(Vec2::new(50.0, 25.0), 100, 50), [0.0, 0.0]);
        // Un punto de la mitad superior de la vista tiene NDC y positivo.
        assert!(to_ndc(Vec2::new(0.0, 10.0), 100, 50)[1] > 0.0);
    }

    /// Una imagen subida al atlas ocupa su rect y un elemento con esa textura
    /// la muestrea (mode 1) en vez de pintar solo el color de fondo.
    #[test]
    fn uploaded_image_is_sampled_by_the_quad() {
        let mut atlas = UiAtlas::without_font();
        let rgba = [255u8, 0, 0, 255].repeat(4);
        assert!(atlas.add_image("assets/ui/rojo.png", 2, 2, &rgba));
        assert!(atlas.has_image("assets/ui/rojo.png"));
        let vertices = atlas.build_vertices(
            &[UiItem {
                texture: Some("assets/ui/rojo.png".into()),
                tint_color: [0.5, 0.5, 0.5, 1.0],
                ..Default::default()
            }],
            100,
            100,
        );
        assert!(!vertices.is_empty());
        assert!(vertices.iter().all(|vertex| vertex.mode == 1.0));
        assert_eq!(vertices[0].color, [0.5, 0.5, 0.5, 1.0]);
    }

    /// D129: la parte superior del quad 2D muestrea la parte superior del
    /// atlas (ab_glyph ya rasteriza en orientación de pantalla) y el espacio
    /// avanza el cursor aunque no tenga bitmap.
    #[test]
    fn glyph_quads_map_uv_top_to_top_and_spaces_advance() {
        let mut vertices = Vec::new();
        push_quad(
            &mut vertices,
            Vec2::ZERO,
            Vec2::splat(5.0),
            0.0,
            [1.0; 4],
            [0.0; 4],
            0.0,
            0.0,
            Some([0.25, 0.1, 0.75, 0.3]),
            1.0,
            None,
            100,
            100,
        );
        let top = vertices
            .iter()
            .find(|vertex| vertex.local[1] < 0.0)
            .expect("vértice superior");
        assert_eq!(top.uv[1], 0.1, "arriba del quad = arriba del atlas");
        let bottom = vertices
            .iter()
            .find(|vertex| vertex.local[1] > 0.0)
            .expect("vértice inferior");
        assert_eq!(bottom.uv[1], 0.3);
        // "a b": el avance del espacio (3) separa los dos glifos (5).
        assert_eq!(pen_positions(&[5.0, 3.0, 5.0]), vec![0.0, 5.0, 8.0]);
    }

    /// Con imagen cargada y `background_color` opaco se emite primero el quad
    /// sólido de fondo (mode 0) y encima el de la imagen (mode 1) con
    /// `tint_color`; con fondo transparente solo se dibuja la imagen.
    #[test]
    fn image_with_background_draws_solid_quad_under_the_texture() {
        let mut atlas = UiAtlas::without_font();
        let rgba = [255u8, 0, 0, 0].repeat(4);
        assert!(atlas.add_image("assets/ui/icono.png", 2, 2, &rgba));
        let vertices = atlas.build_vertices(
            &[UiItem {
                position: [50.0, 50.0],
                size: [20.0, 20.0],
                texture: Some("assets/ui/icono.png".into()),
                background_color: [0.1, 0.2, 0.3, 1.0],
                tint_color: [1.0, 1.0, 1.0, 0.5],
                corner_radius: 4.0,
                ..Default::default()
            }],
            100,
            100,
        );
        assert_eq!(vertices.len(), UI_VERTICES_PER_QUAD * 2);
        let background = &vertices[..UI_VERTICES_PER_QUAD];
        let image = &vertices[UI_VERTICES_PER_QUAD..];
        assert!(
            background
                .iter()
                .all(|vertex| vertex.mode == 0.0 && vertex.color == [0.1, 0.2, 0.3, 1.0]),
            "el fondo sólido va primero y con background_color"
        );
        assert!(
            background.iter().all(|vertex| vertex.corner_radius == 4.0),
            "el fondo conserva las esquinas redondeadas"
        );
        assert!(
            image
                .iter()
                .all(|vertex| vertex.mode == 1.0 && vertex.color == [1.0, 1.0, 1.0, 0.5]),
            "la imagen va encima y usa tint_color"
        );
        assert!(image.iter().all(|vertex| vertex.corner_radius == 4.0));

        let only_image = atlas.build_vertices(
            &[UiItem {
                position: [50.0, 50.0],
                size: [20.0, 20.0],
                texture: Some("assets/ui/icono.png".into()),
                background_color: [0.1, 0.2, 0.3, 0.0],
                ..Default::default()
            }],
            100,
            100,
        );
        assert_eq!(
            only_image.len(),
            UI_VERTICES_PER_QUAD,
            "con fondo transparente no se emite quad de fondo"
        );
        assert!(only_image.iter().all(|vertex| vertex.mode == 1.0));
    }

    /// El mismo criterio en el pase 3D diegético: fondo sólido debajo de la
    /// imagen cuando `background_color` es opaco.
    #[test]
    fn image_with_background_draws_solid_quad_before_the_texture_in_3d() {
        let mut atlas = UiAtlas::without_font();
        let rgba = [255u8, 0, 0, 0].repeat(4);
        assert!(atlas.add_image("assets/ui/icono.png", 2, 2, &rgba));
        let item = Ui3dItem {
            position: [0.0, 0.0],
            size: [20.0, 20.0],
            texture: Some("assets/ui/icono.png".into()),
            background_color: [0.1, 0.2, 0.3, 1.0],
            tint_color: [1.0, 1.0, 1.0, 0.5],
            corner_radius: 4.0,
            ..Default::default()
        };
        let vertices = atlas.build_3d_vertices(&[item]);
        assert_eq!(vertices.len(), 12);
        assert!(
            vertices[..6]
                .iter()
                .all(|vertex| vertex.mode == 0.0 && vertex.color == [0.1, 0.2, 0.3, 1.0])
        );
        assert!(
            vertices[6..]
                .iter()
                .all(|vertex| vertex.mode == 1.0 && vertex.color == [1.0, 1.0, 1.0, 0.5])
        );
    }

    /// `clip_rect` en píxeles recorta el quad 2D: un cuadrado centrado en
    /// (50,50) de 40x40 recortado a [40,60]x[40,60] deja vértices solo dentro
    /// del recorte; totalmente fuera no emite nada.
    #[test]
    fn clip_rect_clips_the_2d_quad_geometry() {
        let mut atlas = UiAtlas::without_font();
        let vertices = atlas.build_vertices(
            &[UiItem {
                position: [50.0, 50.0],
                size: [40.0, 40.0],
                background_color: [1.0, 0.0, 0.0, 1.0],
                clip_rect: Some([40.0, 40.0, 60.0, 60.0]),
                ..Default::default()
            }],
            100,
            100,
        );
        assert_eq!(vertices.len(), UI_VERTICES_PER_QUAD);
        for vertex in &vertices {
            let x = (vertex.position[0] + 1.0) * 0.5 * 100.0;
            let y = (1.0 - vertex.position[1]) * 0.5 * 100.0;
            let eps = 1e-3;
            assert!(
                x >= 40.0 - eps && x <= 60.0 + eps && y >= 40.0 - eps && y <= 60.0 + eps,
                "vértice dentro del recorte: ({x}, {y})"
            );
        }

        let outside = atlas.build_vertices(
            &[UiItem {
                position: [50.0, 50.0],
                size: [40.0, 40.0],
                background_color: [1.0, 0.0, 0.0, 1.0],
                clip_rect: Some([80.0, 80.0, 90.0, 90.0]),
                ..Default::default()
            }],
            100,
            100,
        );
        assert!(outside.is_empty(), "fuera del recorte no hay vértices");
    }

    /// El recorte también se aplica a los glifos del texto: con el recorte en
    /// la mitad izquierda, ningún vértice (quad de fondo ni glifos) lo cruza.
    #[test]
    fn clip_rect_clips_the_2d_text_glyphs() {
        let mut atlas = UiAtlas::without_font();
        atlas.font = Some(
            FontVec::try_from_vec(
                include_bytes!("../../gn-editor/assets/fonts/Inter-Regular.ttf").to_vec(),
            )
            .expect("la fuente Inter embebida es un TTF válido"),
        );
        let vertices = atlas.build_vertices(
            &[UiItem {
                position: [50.0, 50.0],
                size: [100.0, 40.0],
                background_color: [1.0, 0.0, 0.0, 1.0],
                text: "HHHH".into(),
                font_size: 32.0,
                clip_rect: Some([0.0, 0.0, 50.0, 100.0]),
                ..Default::default()
            }],
            100,
            100,
        );
        assert!(
            vertices.iter().any(|vertex| vertex.mode == 1.0),
            "hay glifos dibujados dentro del recorte"
        );
        for vertex in &vertices {
            let x = (vertex.position[0] + 1.0) * 0.5 * 100.0;
            let y = (1.0 - vertex.position[1]) * 0.5 * 100.0;
            assert!(
                x <= 50.0 + 1e-3 && (0.0..=100.0).contains(&y),
                "vértice (incluido texto) dentro del recorte: ({x}, {y})"
            );
        }
    }
}
