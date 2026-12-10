//! Selección de entidad del editor (etapa 2, D84): estado puro y
//! testeable sin ventana. La selección guarda el `Entity` generacional de
//! `gn-scene`; al validar contra el mundo, un handle obsoleto (entidad
//! destruida) se limpia solo. El intercambio con el Viewport usa el pass
//! de picking de `gn-rhi`: cada entidad dibujable recibe un color plano
//! único a partir de su posición en `World::entities()`.

use gn_rhi::{DrawItem, PickItem};
use gn_scene::{Entity, World};

/// Selección actual: una entidad o ninguna. Sin multiselección por ahora.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    selected: Option<Entity>,
}

impl Selection {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn selected(&self) -> Option<Entity> {
        self.selected
    }

    /// Selecciona `entity` (`None` = deseleccionar). Devuelve `true` si la
    /// selección cambió.
    pub fn select(&mut self, entity: Option<Entity>) -> bool {
        if self.selected == entity {
            return false;
        }
        self.selected = entity;
        true
    }

    /// Comprueba que la selección sigue viva en el mundo. Si ya no existe,
    /// la limpia. Devuelve `true` si la limpió.
    pub fn validate(&mut self, world: &World) -> bool {
        match self.selected {
            Some(entity) if !world.contains(entity) => {
                self.selected = None;
                true
            }
            _ => false,
        }
    }
}

/// Color de picking para la entidad en la posición `index` dentro de
/// `World::entities()`: el valor `index + 1` en RGB de 24 bits (`0` es el
/// fondo). `None` si no hay color disponible (más de 16M de entidades).
pub fn pick_color(index: usize) -> Option<[u8; 3]> {
    let value = u32::try_from(index).ok()?.checked_add(1)?;
    if value > 0x00FF_FFFF {
        return None;
    }
    Some([(value >> 16) as u8, (value >> 8) as u8, value as u8])
}

/// Entidad cuyo color de picking es `rgb`, o `None` si es el fondo u otro
/// valor que no corresponde a ninguna entidad viva listada.
pub fn entity_at_color(rgb: [u8; 3], entities: &[Entity]) -> Option<Entity> {
    let value = u32::from(rgb[0]) << 16 | u32::from(rgb[1]) << 8 | u32::from(rgb[2]);
    if value == 0 {
        return None;
    }
    entities.get((value - 1) as usize).copied()
}

/// Color de picking de `entity` según su posición en `World::entities()`
/// (lo mismo que le asigna [`pick_items`]). `None` si no está en el mundo.
pub fn pick_color_for(world: &World, entity: Entity) -> Option<[u8; 3]> {
    let position = world
        .entities()
        .iter()
        .position(|candidate| *candidate == entity)?;
    pick_color(position)
}

/// Ítems a dibujar en el pass de picking: una entrada por entidad con
/// `MeshRenderer` y matriz global; la luz (sin malla) nunca aparece.
pub fn pick_items(world: &World) -> Vec<PickItem> {
    world
        .entities()
        .into_iter()
        .enumerate()
        .filter_map(|(index, entity)| {
            let renderer = world.mesh_renderer_of(entity)?;
            let model = world.global_transform_of(entity)?;
            let id = pick_color(index)?;
            Some(PickItem {
                item: DrawItem {
                    mesh: renderer.mesh,
                    material: renderer.material,
                    model,
                },
                id,
            })
        })
        .collect()
}

/// Traduce un click en puntos de egui a píxel del render del viewport.
/// `(rect_min, rect_size)` es el rect del panel en puntos; sobre el borde
/// inclusive vale el último píxel.
pub fn click_pixel(
    rect_min: (f32, f32),
    rect_size: (f32, f32),
    pixels_per_point: f32,
    click: (f32, f32),
    render_size: (u32, u32),
) -> Option<(u32, u32)> {
    let (width, height) = render_size;
    if width == 0 || height == 0 || pixels_per_point <= 0.0 {
        return None;
    }
    let rel_x = click.0 - rect_min.0;
    let rel_y = click.1 - rect_min.1;
    if rel_x < 0.0 || rel_y < 0.0 || rel_x > rect_size.0 || rel_y > rect_size.1 {
        return None;
    }
    let x = (rel_x * pixels_per_point).floor() as u32;
    let y = (rel_y * pixels_per_point).floor() as u32;
    Some((x.min(width - 1), y.min(height - 1)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gn_core::store::{Handle, MaterialTag, MeshTag};
    use gn_math::Vec3;
    use gn_scene::{MeshRenderer, Name, Transform};

    #[test]
    fn pick_color_roundtrips_through_entity_at_color() {
        let mut world = World::new();
        let entities: Vec<Entity> = (0..300).map(|_| world.spawn()).collect();
        for index in [0usize, 1, 2, 255, 256, 299] {
            let color = pick_color(index).expect("color disponible");
            assert_eq!(entity_at_color(color, &entities), Some(entities[index]));
        }
        assert_eq!(pick_color(0x00FF_FFFE), Some([0xFF, 0xFF, 0xFF]));
        assert_eq!(pick_color(0x00FF_FFFF), None);
        assert_eq!(entity_at_color([0, 0, 0], &entities), None);
        assert_eq!(entity_at_color([1, 2, 3], &entities), None);
    }

    #[test]
    fn selection_validates_against_world() {
        let mut world = World::new();
        let entity = world.spawn();
        let mut selection = Selection::new();
        assert_eq!(selection.selected(), None);
        assert!(selection.select(Some(entity)));
        assert!(
            !selection.select(Some(entity)),
            "reelegir la misma no cambia"
        );
        assert!(!selection.validate(&world));
        assert_eq!(selection.selected(), Some(entity));

        world.despawn(entity);
        assert!(selection.validate(&world), "una entidad muerta se limpia");
        assert_eq!(selection.selected(), None);
        assert!(!selection.validate(&world));

        // Re-seleccionar el handle muerto se vuelve a limpiar al validar.
        assert!(selection.select(Some(entity)));
        assert!(selection.validate(&world));
        assert_eq!(selection.selected(), None);
    }

    #[test]
    fn pick_items_skip_entities_without_mesh_and_use_global_matrix() {
        let mut world = World::new();
        let light = world.spawn();
        world.insert(light, Name("luz".into())).unwrap();
        let cube = world.spawn();
        world
            .insert(
                cube,
                Transform {
                    translation: Vec3::new(0.0, 0.5, 0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        let mesh: Handle<MeshTag> = Handle::stale(0, 0);
        let material: Handle<MaterialTag> = Handle::stale(0, 0);
        world
            .insert(
                cube,
                MeshRenderer {
                    mesh: mesh.clone(),
                    material: material.clone(),
                },
            )
            .unwrap();
        world.propagate();

        let items = pick_items(&world);
        assert_eq!(items.len(), 1, "la luz sin malla nunca se recoge");
        // La posición 1 en `entities()` (la luz es la 0) codifica el color.
        assert_eq!(items[0].id, pick_color(1).unwrap());
        assert_eq!(
            items[0].item.model.transform_point3(Vec3::ZERO),
            Vec3::new(0.0, 0.5, 0.0)
        );
        let entities = world.entities();
        assert_eq!(
            entity_at_color(items[0].id, &entities),
            Some(cube),
            "el color decodifica a la entidad correcta"
        );
        assert_eq!(pick_color_for(&world, cube), Some(items[0].id));
        assert_eq!(
            pick_color_for(&world, light),
            pick_color(0),
            "la luz tiene color en la enumeración, aunque sin ítem que dibujar"
        );
    }

    #[test]
    fn click_pixel_maps_points_to_render_pixels() {
        // Rect en (100, 50) de 400x300 puntos a 2 px/punto: render 800x600.
        let render = (800, 600);
        assert_eq!(
            click_pixel((100.0, 50.0), (400.0, 300.0), 2.0, (100.0, 50.0), render),
            Some((0, 0))
        );
        assert_eq!(
            click_pixel((100.0, 50.0), (400.0, 300.0), 2.0, (300.0, 200.0), render),
            Some((400, 300))
        );
        assert_eq!(
            click_pixel((100.0, 50.0), (400.0, 300.0), 2.0, (500.0, 350.0), render),
            Some((799, 599)),
            "el borde inclusive cae en el último píxel"
        );
        assert_eq!(
            click_pixel((100.0, 50.0), (400.0, 300.0), 2.0, (99.0, 200.0), render),
            None
        );
        assert_eq!(
            click_pixel((100.0, 50.0), (400.0, 300.0), 2.0, (300.0, 200.0), (0, 0)),
            None
        );
    }
}
