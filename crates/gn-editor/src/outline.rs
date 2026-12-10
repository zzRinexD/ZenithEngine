//! Contorno de la entidad seleccionada en el Viewport (D85, en GPU desde
//! D87): el anillo se compone en `gn-rhi` a pantalla completa dilatando la
//! máscara de picking, a coste de CPU cero por frame; aquí solo se decide
//! si hay contorno y con qué color de picking.
//!
//! El color es blanco fijo (decisión del usuario: primero un solo color y
//! ya veremos el contraste dinámico). La elección del color está aislada
//! en [`OUTLINE_RGBA`] para cambiarla sin tocar el resto.

use gn_rhi::{OutlineSpec, PickItem};
use gn_scene::World;

use crate::selection::{Selection, pick_color_for};

/// Grosor del anillo en píxeles del render, hacia fuera de la silueta.
pub const OUTLINE_THICKNESS_PX: u32 = 2;

/// Color del contorno (RGBA). Blanco fijo en esta etapa (D85/D87).
pub const OUTLINE_RGBA: [u8; 4] = [255, 255, 255, 255];

/// Especificación del contorno para el renderer, o `None` si no hay
/// selección recogible (ninguna, o una entidad sin malla como la luz,
/// que no genera ítems en el pass de picking).
pub fn outline_spec<'a>(
    world: &World,
    selection: Selection,
    items: &'a [PickItem],
) -> Option<OutlineSpec<'a>> {
    let entity = selection.selected()?;
    let selected_id = pick_color_for(world, entity)?;
    if !items.iter().any(|item| item.id == selected_id) {
        return None;
    }
    Some(OutlineSpec {
        items,
        selected_id,
        thickness_px: OUTLINE_THICKNESS_PX,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::selection::pick_items;
    use gn_core::store::{Handle, MaterialTag, MeshTag};
    use gn_scene::{MeshRenderer, Name};

    #[test]
    fn spec_is_none_without_selection_or_mesh() {
        let mut world = World::new();
        let light = world.spawn();
        world.insert(light, Name("luz".into())).unwrap();
        let cube = world.spawn();
        world
            .insert(
                cube,
                MeshRenderer {
                    mesh: Handle::<MeshTag>::stale(0, 0),
                    material: Handle::<MaterialTag>::stale(0, 0),
                },
            )
            .unwrap();
        world.propagate();

        let items = pick_items(&world);
        let mut selection = Selection::new();
        assert!(outline_spec(&world, selection, &items).is_none());

        selection.select(Some(light));
        assert!(
            outline_spec(&world, selection, &items).is_none(),
            "la luz no tiene malla: sin contorno"
        );

        selection.select(Some(cube));
        let spec = outline_spec(&world, selection, &items).expect("el cubo sí se contornea");
        assert_eq!(spec.thickness_px, OUTLINE_THICKNESS_PX);
        assert_eq!(spec.selected_id, items[0].id);
    }
}
