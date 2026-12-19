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

/// Vista del contenido del Explorador: cuadrícula de tarjetas o lista.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExplorerView {
    #[default]
    Grid,
    List,
}

/// Estado del panel Explorador: plegados, selección, renombrado, carpeta
/// actual, búsqueda, vista y zoom.
#[derive(Debug, Clone)]
pub struct ExplorerState {
    folded: HashSet<PathBuf>,
    selected: Option<PathBuf>,
    renaming: Option<ExplorerRenaming>,
    /// Carpeta cuyo contenido se muestra (vacía = raíz del proyecto).
    current_dir: PathBuf,
    /// Texto del buscador: filtra el contenido, no el árbol de carpetas.
    search: String,
    /// Vista del contenido y zoom de los iconos de la cuadrícula (0..1).
    view: ExplorerView,
    zoom: f32,
}

impl Default for ExplorerState {
    fn default() -> Self {
        Self {
            folded: HashSet::new(),
            selected: None,
            renaming: None,
            current_dir: PathBuf::new(),
            search: String::new(),
            view: ExplorerView::Grid,
            // Punto medio: iconos medianos por defecto.
            zoom: 0.5,
        }
    }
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

    pub fn current_dir(&self) -> &Path {
        &self.current_dir
    }

    /// Entra en una carpeta (la que muestra la cuadrícula y la miga).
    pub fn set_current_dir(&mut self, path: PathBuf) {
        self.current_dir = path;
    }

    pub fn search(&self) -> &str {
        &self.search
    }

    pub fn set_search(&mut self, text: String) {
        self.search = text;
    }

    pub fn view(&self) -> ExplorerView {
        self.view
    }

    pub fn toggle_view(&mut self) {
        self.view = match self.view {
            ExplorerView::Grid => ExplorerView::List,
            ExplorerView::List => ExplorerView::Grid,
        };
    }

    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    pub fn set_zoom(&mut self, zoom: f32) {
        self.zoom = zoom.clamp(0.0, 1.0);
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
        if root.find(&self.current_dir).is_none() {
            self.current_dir = PathBuf::new();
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

/// Filas del árbol de carpetas del panel (solo carpetas, con plegado y
/// profundidad): la navegación de la izquierda. La primera fila es la
/// propia carpeta del proyecto (ruta vacía), y `assets`, `scenes` y lo
/// demás cuelgan de ella como en el disco.
pub fn folder_rows(root: &ProjectEntry, state: &ExplorerState) -> Vec<ExplorerRow> {
    let mut rows = Vec::new();
    push_folder(root, 0, state, &mut rows);
    rows
}

fn push_folder(
    entry: &ProjectEntry,
    depth: usize,
    state: &ExplorerState,
    rows: &mut Vec<ExplorerRow>,
) {
    if !entry.is_folder() {
        return;
    }
    let has_children = entry.children.iter().any(ProjectEntry::is_folder);
    rows.push(ExplorerRow {
        path: entry.path.clone(),
        name: entry.name.clone(),
        depth,
        kind: entry.kind,
        has_children,
    });
    if has_children && !state.is_folded(&entry.path) {
        for child in &entry.children {
            push_folder(child, depth + 1, state, rows);
        }
    }
}

/// Entradas de la carpeta `current` para la cuadrícula/lista, filtradas
/// por `search` (subcadena sin distinguir mayúsculas; vacío = todo).
/// Sin flechas de plegado: aquí se navega con doble click, no plegando.
pub fn folder_entries(root: &ProjectEntry, current: &Path, search: &str) -> Vec<ExplorerRow> {
    let Some(folder) = root.find(current) else {
        return Vec::new();
    };
    let needle = search.trim().to_lowercase();
    folder
        .children
        .iter()
        .filter(|child| needle.is_empty() || child.name.to_lowercase().contains(&needle))
        .map(|child| ExplorerRow {
            path: child.path.clone(),
            name: child.name.clone(),
            depth: 0,
            kind: child.kind,
            has_children: false,
        })
        .collect()
}

/// Segmentos de la miga de pan para `current`, desde la raíz (ruta
/// vacía) hasta la carpeta actual:
/// `""`, `"scenes"`, `"scenes/sub"` → `["", "scenes", "scenes/sub"]`.
pub fn breadcrumb(current: &Path) -> Vec<PathBuf> {
    let mut segments: Vec<PathBuf> = current.ancestors().map(Path::to_path_buf).collect();
    segments.reverse();
    segments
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
    fn folder_rows_list_only_folders_with_folding() {
        let nested = entry(
            "",
            ProjectFileKind::Folder,
            vec![entry(
                "scenes",
                ProjectFileKind::Folder,
                vec![entry("scenes/sub", ProjectFileKind::Folder, Vec::new())],
            )],
        );
        let mut state = ExplorerState::new();
        let rows = folder_rows(&nested, &state);
        let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(
            names,
            ["", "scenes", "sub"],
            "la raíz del proyecto primero, luego solo carpetas con profundidad"
        );
        assert!(rows[0].has_children);
        assert_eq!(rows[1].depth, 1);
        assert_eq!(rows[2].depth, 2);

        state.toggle(Path::new("scenes"));
        let rows = folder_rows(&nested, &state);
        assert_eq!(
            rows.len(),
            2,
            "plegada sigue saliendo (con la raíz), sus hijas no"
        );
    }

    #[test]
    fn folder_entries_are_filtered_by_search() {
        let rows = folder_entries(&tree(), Path::new(""), "");
        let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, ["scenes", "b.png"], "solo el contenido de la raíz");

        let rows = folder_entries(&tree(), Path::new(""), "B");
        let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, ["b.png"], "búsqueda sin distinguir mayúsculas");

        let rows = folder_entries(&tree(), Path::new("scenes"), "");
        let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, ["a.zen"]);

        assert!(
            folder_entries(&tree(), Path::new("no-existe"), "").is_empty(),
            "una carpeta que no está en el árbol no muestra nada"
        );
    }

    #[test]
    fn breadcrumb_goes_from_root_to_current() {
        assert_eq!(breadcrumb(Path::new("")), vec![PathBuf::from("")]);
        assert_eq!(
            breadcrumb(Path::new("scenes/sub")),
            vec![
                PathBuf::from(""),
                PathBuf::from("scenes"),
                PathBuf::from("scenes/sub")
            ]
        );
    }

    #[test]
    fn view_zoom_and_current_dir_state() {
        let mut state = ExplorerState::new();
        assert_eq!(state.view(), ExplorerView::Grid);
        state.toggle_view();
        assert_eq!(state.view(), ExplorerView::List);
        state.set_zoom(3.0);
        assert_eq!(state.zoom(), 1.0, "el zoom se acota a 0..1");
        state.set_current_dir(PathBuf::from("scenes"));
        state.prune(&tree());
        assert_eq!(state.current_dir(), Path::new("scenes"));
        state.set_current_dir(PathBuf::from("fantasma"));
        state.prune(&tree());
        assert_eq!(state.current_dir(), Path::new(""), "vuelve a la raíz");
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
