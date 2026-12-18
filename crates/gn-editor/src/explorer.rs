//! Estado y filas del panel Explorador: el árbol del proyecto aplanado
//! a filas visibles según los plegados, puro y testeable sin ventana.
//! El panel solo pinta estas filas y traduce clicks en plegar,
//! seleccionar o renombrar sobre [`ExplorerState`].

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::project::{ProjectEntry, ProjectFileKind};

/// Renombrado en curso de una entrada del Explorador (campo de texto
/// en la propia fila).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExplorerRenaming {
    /// Ruta relativa al proyecto de la entrada que se renombra.
    pub path: PathBuf,
    /// Texto en edición (el nombre del archivo).
    pub buffer: String,
    /// Al entrar, pedir foco y seleccionar todo una sola vez.
    pub focus: bool,
}

/// Estado del panel Explorador: plegados, selección y renombrado.
#[derive(Debug, Clone, Default)]
pub struct ExplorerState {
    folded: HashSet<PathBuf>,
    selected: Option<PathBuf>,
    renaming: Option<ExplorerRenaming>,
}

impl ExplorerState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_folded(&self, path: &Path) -> bool {
        self.folded.contains(path)
    }

    /// Pliega o despliega una carpeta. Devuelve el nuevo estado
    /// (`true` = plegada).
    pub fn toggle(&mut self, path: &Path) -> bool {
        if self.folded.remove(path) {
            false
        } else {
            self.folded.insert(path.to_path_buf());
            true
        }
    }

    /// Despliega una carpeta si estaba plegada (p. ej. para ver una
    /// escena recién creada dentro).
    pub fn expand(&mut self, path: &Path) {
        self.folded.remove(path);
    }

    pub fn selected(&self) -> Option<&Path> {
        self.selected.as_deref()
    }

    pub fn select(&mut self, path: Option<PathBuf>) -> bool {
        if self.selected == path {
            return false;
        }
        self.selected = path;
        true
    }

    pub fn renaming(&self) -> Option<&ExplorerRenaming> {
        self.renaming.as_ref()
    }

    /// Empieza a renombrar `path` con `name` como texto inicial y todo
    /// seleccionado.
    pub fn start_rename(&mut self, path: &Path, name: String) {
        self.renaming = Some(ExplorerRenaming {
            path: path.to_path_buf(),
            buffer: name,
            focus: true,
        });
    }

    pub fn renaming_mut(&mut self) -> Option<&mut ExplorerRenaming> {
        self.renaming.as_mut()
    }

    /// Termina el renombrado en curso y devuelve su estado final.
    pub fn take_rename(&mut self) -> Option<ExplorerRenaming> {
        self.renaming.take()
    }

    /// Quita del estado las rutas que ya no existen en el árbol.
    pub fn prune(&mut self, root: &ProjectEntry) {
        self.folded.retain(|path| root.find(path).is_some());
        if let Some(selected) = &self.selected
            && root.find(selected).is_none()
        {
            self.selected = None;
        }
        if let Some(renaming) = &self.renaming
            && root.find(&renaming.path).is_none()
        {
            self.renaming = None;
        }
    }
}

/// Una fila visible del Explorador (árbol aplanado).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExplorerRow {
    /// Ruta relativa a la raíz del proyecto.
    pub path: PathBuf,
    pub name: String,
    pub depth: usize,
    pub kind: ProjectFileKind,
    /// Tiene hijos (flecha de plegar/desplegar).
    pub has_children: bool,
}

/// Filas visibles del árbol: recorrido en profundidad sin las ramas
/// plegadas. La raíz del proyecto no es una fila (su contenido empieza
/// en profundidad 0).
pub fn visible_rows(root: &ProjectEntry, state: &ExplorerState) -> Vec<ExplorerRow> {
    let mut rows = Vec::new();
    for child in &root.children {
        push_entry(child, 0, state, &mut rows);
    }
    rows
}

fn push_entry(
    entry: &ProjectEntry,
    depth: usize,
    state: &ExplorerState,
    rows: &mut Vec<ExplorerRow>,
) {
    let has_children = entry.is_folder() && !entry.children.is_empty();
    rows.push(ExplorerRow {
        path: entry.path.clone(),
        name: entry.name.clone(),
        depth,
        kind: entry.kind,
        has_children,
    });
    if has_children && !state.is_folded(&entry.path) {
        for child in &entry.children {
            push_entry(child, depth + 1, state, rows);
        }
    }
}

/// ¿Se puede mover `source` dentro de la carpeta `target` (rutas
/// relativas al proyecto; `target` vacío = raíz)? Rechaza soltar sobre
/// sí misma, dentro de un descendiente suyo o donde ya está (no-op).
pub fn can_move_into(source: &Path, target: &Path) -> bool {
    if source.as_os_str().is_empty() {
        return false;
    }
    // Dentro de sí misma o de un descendiente se perdería el árbol.
    if target.starts_with(source) {
        return false;
    }
    source.parent() != Some(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, kind: ProjectFileKind, children: Vec<ProjectEntry>) -> ProjectEntry {
        ProjectEntry {
            path: PathBuf::from(path),
            name: Path::new(path)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            kind,
            children,
        }
    }

    /// Árbol de prueba:
    /// ```text
    /// scenes/
    ///   a.zen
    /// b.png
    /// ```
    fn tree() -> ProjectEntry {
        entry(
            "",
            ProjectFileKind::Folder,
            vec![
                entry(
                    "scenes",
                    ProjectFileKind::Folder,
                    vec![entry("scenes/a.zen", ProjectFileKind::Scene, Vec::new())],
                ),
                entry("b.png", ProjectFileKind::Image, Vec::new()),
            ],
        )
    }

    #[test]
    fn rows_follow_depth_and_hide_folded_branches() {
        let mut state = ExplorerState::new();
        let rows = visible_rows(&tree(), &state);
        let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, ["scenes", "a.zen", "b.png"]);
        assert_eq!(rows[0].depth, 0);
        assert_eq!(rows[1].depth, 1);
        assert!(rows[0].has_children);
        assert!(!rows[1].has_children);
        assert_eq!(rows[1].kind, ProjectFileKind::Scene);

        assert!(state.toggle(Path::new("scenes")), "se pliega");
        let rows = visible_rows(&tree(), &state);
        let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, ["scenes", "b.png"], "los hijos plegados no salen");
        assert!(!state.toggle(Path::new("scenes")), "se despliega");
    }

    #[test]
    fn selection_changes_only_when_it_changes() {
        let mut state = ExplorerState::new();
        assert!(state.select(Some(PathBuf::from("b.png"))));
        assert!(!state.select(Some(PathBuf::from("b.png"))));
        assert_eq!(state.selected(), Some(Path::new("b.png")));
        assert!(state.select(None));
        assert_eq!(state.selected(), None);
    }

    #[test]
    fn can_move_into_rejects_self_descendant_and_noop() {
        // Un archivo a otra carpeta: válido.
        assert!(can_move_into(Path::new("a.zen"), Path::new("scenes")));
        // A su carpeta actual o a la raíz estando ya en la raíz: no-op.
        assert!(!can_move_into(
            Path::new("scenes/a.zen"),
            Path::new("scenes")
        ));
        assert!(!can_move_into(Path::new("a.zen"), Path::new("")));
        // Una carpeta dentro de sí misma o de un descendiente: inválido.
        assert!(!can_move_into(Path::new("scenes"), Path::new("scenes")));
        assert!(!can_move_into(Path::new("scenes"), Path::new("scenes/sub")));
        // Una carpeta a la raíz desde dentro: válido.
        assert!(can_move_into(Path::new("scenes/sub"), Path::new("")));
        // La raíz no se mueve.
        assert!(!can_move_into(Path::new(""), Path::new("scenes")));
    }

    #[test]
    fn prune_drops_paths_that_left_the_tree() {
        let mut state = ExplorerState::new();
        state.toggle(Path::new("scenes"));
        state.select(Some(PathBuf::from("scenes/a.zen")));
        state.start_rename(Path::new("b.png"), "b".into());
        state.prune(&tree());
        assert!(state.is_folded(Path::new("scenes")));
        assert_eq!(state.selected(), Some(Path::new("scenes/a.zen")));
        assert!(state.renaming().is_some());

        state.select(Some(PathBuf::from("fantasma.zen")));
        state.start_rename(Path::new("fantasma.zen"), "x".into());
        state.prune(&tree());
        assert_eq!(state.selected(), None);
        assert!(state.renaming().is_none());
    }
}
