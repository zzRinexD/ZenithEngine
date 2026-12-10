//! Filas del panel Jerarquía (D80): recorrido en profundidad del mundo,
//! puro y testeable sin ventana. La etapa 1 solo lista; la selección por
//! click llega en la etapa 2 sobre estas mismas filas.

use gn_scene::{Entity, World};

/// Una fila visible de la Jerarquía.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HierarchyRow {
    pub entity: Entity,
    pub depth: usize,
    /// Nombre de la entidad (vacío si nunca se nombró).
    pub label: String,
}

/// Raíces y descendientes en profundidad: primero las raíces por índice,
/// después los hijos de cada una en su orden de emparentado.
pub fn rows(world: &World) -> Vec<HierarchyRow> {
    let mut out = Vec::new();
    for root in world.roots() {
        collect(world, root, 0, &mut out);
    }
    out
}

fn collect(world: &World, entity: Entity, depth: usize, out: &mut Vec<HierarchyRow>) {
    out.push(HierarchyRow {
        entity,
        depth,
        label: world.name_of(entity).unwrap_or_default(),
    });
    for child in world.children(entity) {
        collect(world, child, depth + 1, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gn_scene::Name;

    #[test]
    fn rows_walk_depth_first_with_depths_and_labels() {
        let mut world = World::new();
        let root = world.spawn();
        world.insert(root, Name("raíz".into())).unwrap();
        let child = world.spawn();
        world.insert(child, Name("hija".into())).unwrap();
        let grandchild = world.spawn();
        world.insert(grandchild, Name("nieta".into())).unwrap();
        let lone = world.spawn();
        world.insert(lone, Name("suelta".into())).unwrap();
        world.set_parent(child, root).unwrap();
        world.set_parent(grandchild, child).unwrap();

        let rows = rows(&world);
        let summary: Vec<(&str, usize)> = rows
            .iter()
            .map(|row| (row.label.as_str(), row.depth))
            .collect();
        assert_eq!(
            summary,
            vec![("raíz", 0), ("hija", 1), ("nieta", 2), ("suelta", 0)]
        );
        assert_eq!(rows[1].entity, child);
        assert_eq!(rows[2].entity, grandchild);
    }

    #[test]
    fn empty_world_has_no_rows() {
        assert!(rows(&World::new()).is_empty());
    }
}
