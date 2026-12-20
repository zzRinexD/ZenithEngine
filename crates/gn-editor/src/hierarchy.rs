//! Filas del panel Jerarquía (D80, clicable desde 5d): recorrido en
//! profundidad del mundo, puro y testeable sin ventana. La lista de
//! filas visibles sale de aquí (orden, profundidad y plegados); el
//! panel solo pinta estas filas y traduce clicks en selección o en
//! plegar/desplegar sobre [`HierarchyState`].

use std::collections::HashSet;

use gn_scene::{Entity, World};

/// Tipo de icono de una fila, por lo que la entidad puede dibujarse o
/// recogerse: con malla, luz direccional, o ninguna de las dos (vacía u
/// otra). Si una entidad tuviera malla y luz a la vez manda la malla,
/// que es la que da contorno, gizmo y picking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HierarchyIconKind {
    /// Entidad con `MeshRenderer`.
    Mesh,
    /// Sin malla pero con `DirectionalLight` (la luz de la demo).
    Light,
    /// Carpeta organizativa.
    Folder,
    /// Ni malla ni luz: vacía u otro componente.
    Empty,
}

/// Icono que le toca a la entidad en la Jerarquía.
pub fn icon_kind(world: &World, entity: Entity) -> HierarchyIconKind {
    if world.is_folder(entity) {
        HierarchyIconKind::Folder
    } else if world.mesh_renderer_of(entity).is_some() {
        HierarchyIconKind::Mesh
    } else if world.directional_light_of(entity).is_some() {
        HierarchyIconKind::Light
    } else {
        HierarchyIconKind::Empty
    }
}

/// Etiqueta a mostrar para la entidad: su nombre tal cual, o `unnamed`
/// (texto ya traducido por quien llama) si nunca se nombró o el nombre
/// es solo espacios. Una fila vacía no dice nada al usuario (5d).
pub fn display_label(world: &World, entity: Entity, unnamed: &str) -> String {
    match world.name_of(entity) {
        Some(name) if !name.trim().is_empty() => name,
        _ => unnamed.to_string(),
    }
}

/// Una fila visible de la Jerarquía.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HierarchyRow {
    pub entity: Entity,
    pub depth: usize,
    /// Nombre crudo de la entidad (vacío si nunca se nombró); el texto
    /// a pintar sale de [`display_label`].
    pub label: String,
    /// Icono por tipo de entidad ([`icon_kind`]).
    pub kind: HierarchyIconKind,
    /// Color del icono si es carpeta (resuelto de su `folder_color`).
    pub folder_color: Option<[u8; 3]>,
    /// La entidad tiene hijos (flecha de plegar/desplegar).
    pub has_children: bool,
}

/// Estado de plegado de la Jerarquía (5d): qué entidades están
/// plegadas. Plegar no toca la selección: una entidad seleccionada
/// puede quedar oculta bajo un ancestro plegado (ver
/// [`HierarchyState::collapsed_ancestor_of`]).
#[derive(Debug, Clone, Default)]
pub struct HierarchyState {
    collapsed: HashSet<Entity>,
    /// «Mundo» plegado: oculta todas las filas de la escena.
    world_collapsed: bool,
}

impl HierarchyState {
    pub fn new() -> Self {
        Self::default()
    }

    /// ¿Está plegada la raíz «Mundo»?
    pub fn is_world_collapsed(&self) -> bool {
        self.world_collapsed
    }

    /// Pliega o despliega la raíz «Mundo». Devuelve el nuevo estado
    /// (`true` = plegada).
    pub fn toggle_world(&mut self) -> bool {
        self.world_collapsed = !self.world_collapsed;
        self.world_collapsed
    }

    pub fn is_collapsed(&self, entity: Entity) -> bool {
        self.collapsed.contains(&entity)
    }

    /// Pliega o despliega la entidad. Devuelve el nuevo estado
    /// (`true` = plegada).
    pub fn toggle(&mut self, entity: Entity) -> bool {
        if self.collapsed.remove(&entity) {
            false
        } else {
            self.collapsed.insert(entity);
            true
        }
    }

    /// Despliega la entidad si estaba plegada (p. ej. el destino de un
    /// reemparentado, para que la entidad movida se vea).
    pub fn expand(&mut self, entity: Entity) {
        self.collapsed.remove(&entity);
    }

    /// Ancestro plegado más cercano de `entity` (sin contarse a sí
    /// misma), si lo hay: es la fila visible bajo la que queda oculta.
    pub fn collapsed_ancestor_of(&self, world: &World, entity: Entity) -> Option<Entity> {
        let mut current = world.parent_of(entity)?;
        loop {
            if self.is_collapsed(current) {
                return Some(current);
            }
            current = world.parent_of(current)?;
        }
    }

    /// Quita del estado las entidades que ya no existen en el mundo.
    pub fn prune(&mut self, world: &World) {
        self.collapsed.retain(|entity| world.contains(*entity));
    }
}

/// `true` si `ancestor` es ancestro estricto de `entity` en el mundo.
pub fn is_ancestor_of(world: &World, ancestor: Entity, entity: Entity) -> bool {
    let mut current = world.parent_of(entity);
    while let Some(parent) = current {
        if parent == ancestor {
            return true;
        }
        current = world.parent_of(parent);
    }
    false
}

/// Raíces y descendientes en profundidad sin plegar: primero las
/// raíces por índice, después los hijos de cada una en su orden de
/// emparentado. Equivale a `visible_rows` con el estado vacío.
pub fn rows(world: &World) -> Vec<HierarchyRow> {
    visible_rows(world, &HierarchyState::new())
}

/// Filas visibles respetando los plegados de `state`: un ancestro
/// plegado oculta a todos sus descendientes (la fila del ancestro
/// sigue visible, con `has_children`).
pub fn visible_rows(world: &World, state: &HierarchyState) -> Vec<HierarchyRow> {
    let mut out = Vec::new();
    for root in world.roots() {
        collect(world, root, 0, state, &mut out);
    }
    out
}

fn collect(
    world: &World,
    entity: Entity,
    depth: usize,
    state: &HierarchyState,
    out: &mut Vec<HierarchyRow>,
) {
    let children = world.children(entity);
    out.push(HierarchyRow {
        entity,
        depth,
        label: world.name_of(entity).unwrap_or_default(),
        kind: icon_kind(world, entity),
        folder_color: world.resolve_folder_color(entity),
        has_children: !children.is_empty(),
    });
    if state.is_collapsed(entity) {
        return;
    }
    for child in children {
        collect(world, child, depth + 1, state, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gn_core::store::{Handle, MaterialTag, MeshTag};
    use gn_scene::{DirectionalLight, MeshRenderer, Name};

    fn world_with_tree() -> (World, Entity, Entity, Entity, Entity) {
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
        world.propagate();
        (world, root, child, grandchild, lone)
    }

    #[test]
    fn rows_walk_depth_first_with_depths_and_labels() {
        let (world, _root, child, grandchild, _lone) = world_with_tree();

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

    #[test]
    fn visible_rows_hide_the_descendants_of_a_collapsed_ancestor() {
        let (world, root, child, grandchild, _lone) = world_with_tree();
        let mut state = HierarchyState::new();

        // Plegar la raíz oculta a hija y nieta, pero su fila sigue.
        assert!(state.toggle(root), "plegar devuelve el nuevo estado");
        let rows = visible_rows(&world, &state);
        let labels: Vec<(&str, usize, bool)> = rows
            .iter()
            .map(|row| (row.label.as_str(), row.depth, row.has_children))
            .collect();
        assert_eq!(labels, vec![("raíz", 0, true), ("suelta", 0, false)]);

        // Desplegar la raíz vuelve a mostrar la rama entera.
        assert!(!state.toggle(root));
        let rows = visible_rows(&world, &state);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[1].entity, child);
        assert!(rows[1].has_children, "la hija tiene una nieta");
        assert!(!rows[2].has_children, "la nieta es hoja");
        assert_eq!(rows[2].entity, grandchild);

        // Plegar un nivel intermedio oculta solo lo que cuelga de él.
        assert!(state.toggle(child));
        let rows = visible_rows(&world, &state);
        let labels: Vec<&str> = rows.iter().map(|row| row.label.as_str()).collect();
        assert_eq!(labels, vec!["raíz", "hija", "suelta"]);
    }

    #[test]
    fn icon_kind_distinguishes_mesh_light_and_empty() {
        let mut world = World::new();
        let mesh = world.spawn();
        world
            .insert(
                mesh,
                MeshRenderer {
                    mesh: Handle::<MeshTag>::stale(0, 0),
                    material: Handle::<MaterialTag>::stale(0, 0),
                },
            )
            .unwrap();
        let light = world.spawn();
        world.insert(light, DirectionalLight::default()).unwrap();
        let empty = world.spawn();
        let both = world.spawn();
        world
            .insert(
                both,
                MeshRenderer {
                    mesh: Handle::<MeshTag>::stale(0, 0),
                    material: Handle::<MaterialTag>::stale(0, 0),
                },
            )
            .unwrap();
        world.insert(both, DirectionalLight::default()).unwrap();

        assert_eq!(icon_kind(&world, mesh), HierarchyIconKind::Mesh);
        assert_eq!(icon_kind(&world, light), HierarchyIconKind::Light);
        assert_eq!(icon_kind(&world, empty), HierarchyIconKind::Empty);
        assert_eq!(
            icon_kind(&world, both),
            HierarchyIconKind::Mesh,
            "con malla y luz manda la malla (contorno, gizmo y picking)"
        );
    }

    #[test]
    fn display_label_falls_back_when_the_entity_has_no_name() {
        let mut world = World::new();
        let unnamed = world.spawn();
        let blank = world.spawn();
        world.insert(blank, Name("   ".into())).unwrap();
        let named = world.spawn();
        world.insert(named, Name("Cubo".into())).unwrap();

        assert_eq!(display_label(&world, unnamed, "Sin nombre"), "Sin nombre");
        assert_eq!(display_label(&world, blank, "Sin nombre"), "Sin nombre");
        assert_eq!(display_label(&world, named, "Sin nombre"), "Cubo");
    }

    #[test]
    fn collapsed_ancestor_finds_the_nearest_folded_ancestor() {
        let (world, root, child, grandchild, lone) = world_with_tree();
        let mut state = HierarchyState::new();
        assert_eq!(state.collapsed_ancestor_of(&world, grandchild), None);

        state.toggle(child);
        assert_eq!(
            state.collapsed_ancestor_of(&world, grandchild),
            Some(child),
            "plegada la hija, la nieta queda bajo ella"
        );
        assert_eq!(
            state.collapsed_ancestor_of(&world, child),
            None,
            "la propia fila plegada sigue visible: no se cuenta a sí misma"
        );

        state.toggle(root);
        assert_eq!(
            state.collapsed_ancestor_of(&world, grandchild),
            Some(child),
            "el ancestro plegado más cercano es la hija, aunque la raíz también lo esté"
        );
        assert!(is_ancestor_of(&world, root, grandchild));
        assert!(!is_ancestor_of(&world, grandchild, lone));
        assert!(!is_ancestor_of(&world, root, root), "estricto: sí misma no");
    }

    #[test]
    fn prune_drops_collapsed_entities_that_no_longer_exist() {
        let (mut world, root, child, _grandchild, _lone) = world_with_tree();
        let mut state = HierarchyState::new();
        state.toggle(root);
        state.toggle(child);
        world.despawn(child);
        state.prune(&world);
        assert!(!state.is_collapsed(child), "la hija muerta sale del estado");
        assert!(state.is_collapsed(root), "la raíz viva se conserva plegada");
    }
}
