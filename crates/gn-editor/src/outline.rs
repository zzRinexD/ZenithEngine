//! Contorno de la entidad seleccionada en el Viewport (D85): se dilata la
//! máscara de picking de la entidad y se repintan los píxeles del borde en
//! la imagen ya renderizada, antes de subirla a egui. Borde bidimensional
//! de grosor constante en pantalla, como en los editores habituales.
//!
//! El color es ahora blanco fijo (decisión del usuario: primero un solo
//! color y ya veremos el contraste dinámico). La elección del color está
//! aislada en [`OUTLINE_RGBA`] para cambiarla sin tocar el resto.

use gn_core::Camera;
use gn_log::error;
use gn_rhi::{CapturedImage, Renderer};
use gn_scene::World;

use crate::selection::{Selection, pick_color_for, pick_items};

/// Grosor del contorno en píxeles del render, hacia fuera de la silueta.
pub const OUTLINE_THICKNESS_PX: u32 = 2;

/// Color del contorno (RGBA). Blanco fijo en esta etapa (D85).
pub const OUTLINE_RGBA: [u8; 4] = [255, 255, 255, 255];

/// Compone el contorno de la selección sobre `image` (recién renderizada
/// al mismo tamaño que la máscara). Sin selección recogible (ninguna, o
/// una entidad sin malla como la luz) no toca la imagen.
pub fn composite_selection_outline(
    renderer: &mut Renderer,
    camera: &Camera,
    world: &World,
    selection: Selection,
    image: &mut CapturedImage,
) {
    let Some(entity) = selection.selected() else {
        return;
    };
    let Some(id) = pick_color_for(world, entity) else {
        return;
    };
    let items = pick_items(world);
    if !items.iter().any(|item| item.id == id) {
        return;
    }
    match renderer.render_picking(image.width, image.height, camera, &items) {
        Ok(mask) => {
            apply_outline(
                &mut image.rgba,
                &mask.rgba,
                image.width,
                image.height,
                id,
                OUTLINE_THICKNESS_PX,
            );
        }
        Err(err) => {
            error!("viewport: el contorno no se pudo componer (picking): {err}");
        }
    }
}

/// Dilata la región de `mask` con el color `selected_id` hasta
/// `thickness` píxeles (Chebyshev) y pinta lo dilatado —salvo la propia
/// región— con [`OUTLINE_RGBA`] en `rgba`. Sin píxeles seleccionados, con
/// id de fondo (`[0,0,0]`) o con buffers de otro tamaño, no hace nada.
/// Coste acotado a la caja de la entidad más el margen.
pub fn apply_outline(
    rgba: &mut [u8],
    mask: &[u8],
    width: u32,
    height: u32,
    selected_id: [u8; 3],
    thickness: u32,
) {
    let (w, h) = (width as usize, height as usize);
    if thickness == 0 || selected_id == [0, 0, 0] || w == 0 || h == 0 {
        return;
    }
    if rgba.len() != w * h * 4 || mask.len() != w * h * 4 {
        return;
    }
    let t = thickness as usize;
    let is_selected = |x: usize, y: usize| {
        let index = (y * w + x) * 4;
        mask[index] == selected_id[0]
            && mask[index + 1] == selected_id[1]
            && mask[index + 2] == selected_id[2]
    };

    // Caja de la entidad en la máscara.
    let (mut min_x, mut min_y) = (w, h);
    let (mut max_x, mut max_y) = (0usize, 0usize);
    let mut found = false;
    for y in 0..h {
        for x in 0..w {
            if is_selected(x, y) {
                found = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    if !found {
        return;
    }

    let ex0 = min_x.saturating_sub(t);
    let ey0 = min_y.saturating_sub(t);
    let ex1 = (max_x + t).min(w - 1);
    let ey1 = (max_y + t).min(h - 1);
    let ew = ex1 - ex0 + 1;
    let eh = ey1 - ey0 + 1;

    let mut selected = vec![false; ew * eh];
    for y in min_y..=max_y {
        for x in min_x..=max_x {
            if is_selected(x, y) {
                selected[(y - ey0) * ew + (x - ex0)] = true;
            }
        }
    }

    // Dilatación separable: primero horizontal, luego vertical (sumas por
    // prefijo en cada fila/columna, coste lineal en la caja).
    let mut dilated = vec![false; ew * eh];
    let mut prefix = vec![0i32; ew + 1];
    for row in 0..eh {
        let base = row * ew;
        prefix[0] = 0;
        for x in 0..ew {
            prefix[x + 1] = prefix[x] + i32::from(selected[base + x]);
        }
        for x in 0..ew {
            let lo = x.saturating_sub(t);
            let hi = (x + t).min(ew - 1);
            dilated[base + x] = prefix[hi + 1] - prefix[lo] > 0;
        }
    }
    let mut column_prefix = vec![0i32; eh + 1];
    for x in 0..ew {
        column_prefix[0] = 0;
        for y in 0..eh {
            column_prefix[y + 1] = column_prefix[y] + i32::from(dilated[y * ew + x]);
        }
        for y in 0..eh {
            let lo = y.saturating_sub(t);
            let hi = (y + t).min(eh - 1);
            let region_hit = column_prefix[hi + 1] - column_prefix[lo] > 0;
            let index = y * ew + x;
            if region_hit && !selected[index] {
                let pixel = ((ey0 + y) * w + (ex0 + x)) * 4;
                rgba[pixel..pixel + 4].copy_from_slice(&OUTLINE_RGBA);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buffers(width: usize, height: usize) -> (Vec<u8>, Vec<u8>) {
        // Fondo azul en la imagen y sin selección en la máscara.
        let mut rgba = vec![0u8; width * height * 4];
        for pixel in rgba.chunks_mut(4) {
            pixel.copy_from_slice(&[10, 20, 200, 255]);
        }
        let mask = vec![0u8; width * height * 4];
        (rgba, mask)
    }

    fn set(mask: &mut [u8], width: usize, x: usize, y: usize, id: [u8; 3]) {
        let index = (y * width + x) * 4;
        mask[index] = id[0];
        mask[index + 1] = id[1];
        mask[index + 2] = id[2];
        mask[index + 3] = 255;
    }

    fn pixel(rgba: &[u8], width: usize, x: usize, y: usize) -> [u8; 4] {
        let index = (y * width + x) * 4;
        [
            rgba[index],
            rgba[index + 1],
            rgba[index + 2],
            rgba[index + 3],
        ]
    }

    #[test]
    fn outline_rings_selected_square_with_white() {
        let (mut rgba, mut mask) = buffers(9, 9);
        for y in 3..=5 {
            for x in 3..=5 {
                set(&mut mask, 9, x, y, [1, 0, 0]);
            }
        }
        apply_outline(&mut rgba, &mask, 9, 9, [1, 0, 0], 1);

        // Interior intacto.
        assert_eq!(pixel(&rgba, 9, 4, 4), [10, 20, 200, 255]);
        // Anillo de 1 px (también las esquinas, Chebyshev).
        for (x, y) in [
            (3, 2),
            (4, 2),
            (5, 2),
            (2, 3),
            (6, 3),
            (2, 6),
            (6, 6),
            (4, 6),
        ] {
            assert_eq!(pixel(&rgba, 9, x, y), OUTLINE_RGBA, "borde en ({x}, {y})");
        }
        // Más allá del anillo, intacto.
        assert_eq!(pixel(&rgba, 9, 4, 1), [10, 20, 200, 255]);
        assert_eq!(pixel(&rgba, 9, 1, 4), [10, 20, 200, 255]);
        assert_eq!(pixel(&rgba, 9, 0, 0), [10, 20, 200, 255]);
    }

    #[test]
    fn outline_thickness_two_reaches_two_pixels() {
        let (mut rgba, mut mask) = buffers(11, 11);
        set(&mut mask, 11, 5, 5, [7, 0, 0]);
        apply_outline(&mut rgba, &mask, 11, 11, [7, 0, 0], 2);
        assert_eq!(pixel(&rgba, 11, 5, 3), OUTLINE_RGBA);
        assert_eq!(pixel(&rgba, 11, 3, 5), OUTLINE_RGBA);
        assert_eq!(pixel(&rgba, 11, 7, 7), OUTLINE_RGBA);
        assert_eq!(pixel(&rgba, 11, 5, 2), [10, 20, 200, 255]);
        assert_eq!(
            pixel(&rgba, 11, 5, 5),
            [10, 20, 200, 255],
            "el píxel seleccionado no se pinta"
        );
    }

    #[test]
    fn outline_noops_on_background_id_zero_thickness_and_bad_sizes() {
        let (mut rgba, mut mask) = buffers(4, 4);
        set(&mut mask, 4, 1, 1, [1, 0, 0]);
        let original = rgba.clone();
        apply_outline(&mut rgba, &mask, 4, 4, [0, 0, 0], 2);
        assert_eq!(rgba, original);
        apply_outline(&mut rgba, &mask, 4, 4, [1, 0, 0], 0);
        assert_eq!(rgba, original);
        apply_outline(&mut rgba, &mask, 8, 8, [1, 0, 0], 2);
        assert_eq!(
            rgba, original,
            "tamaños que no cuadran con los buffers: sin tocar"
        );
    }

    #[test]
    fn outline_at_image_border_does_not_panic() {
        let (mut rgba, mut mask) = buffers(3, 3);
        set(&mut mask, 3, 0, 0, [2, 0, 0]);
        apply_outline(&mut rgba, &mask, 3, 3, [2, 0, 0], 2);
        assert_eq!(pixel(&rgba, 3, 1, 1), OUTLINE_RGBA);
        assert_eq!(pixel(&rgba, 3, 2, 2), OUTLINE_RGBA);
        assert_eq!(pixel(&rgba, 3, 0, 0), [10, 20, 200, 255]);
    }
}
