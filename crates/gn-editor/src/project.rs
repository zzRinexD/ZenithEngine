//! Proyecto del editor: una carpeta con manifiesto `project.gnproj`.
//!
//! La escena (`.gng`) es solo los datos del mundo; el proyecto es la
//! carpeta que la contiene junto con sus assets y subcarpetas. Este
//! módulo es puro (sin egui ni ventana): crear/abrir el proyecto,
//! validar el manifiesto y escanear el árbol real de archivos que
//! pinta el Explorador.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Nombre del manifiesto que identifica la carpeta como proyecto.
pub const PROJECT_MANIFEST: &str = "project.gnproj";

/// Versión del formato del manifiesto.
pub const PROJECT_VERSION: u32 = 1;

/// Profundidad máxima del escaneo del Explorador: un proyecto colgado
/// de una carpeta enorme no puede congelar el editor.
pub const MAX_SCAN_DEPTH: usize = 16;

/// Carpetas que el Explorador nunca recorre (ruido de build/repos).
pub const SKIPPED_DIRS: [&str; 3] = [".git", "target", "node_modules"];

/// Error del proyecto: siempre con el motivo en texto.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectError {
    /// Fallo del sistema de archivos (texto con ruta y causa).
    Io(String),
    /// El manifiesto no es válido o el proyecto no existe.
    Malformed(String),
}

impl std::fmt::Display for ProjectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProjectError::Io(reason) => write!(f, "error de archivos del proyecto: {reason}"),
            ProjectError::Malformed(reason) => write!(f, "proyecto no válido: {reason}"),
        }
    }
}

impl std::error::Error for ProjectError {}

/// Contenido del manifiesto `project.gnproj`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectManifest {
    /// Nombre visible del proyecto.
    pub name: String,
    /// Versión del formato del manifiesto.
    pub version: u32,
}

impl ProjectManifest {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            version: PROJECT_VERSION,
        }
    }

    /// Serializa a JSON legible (diff amigable en git).
    pub fn to_json(&self) -> Result<String, ProjectError> {
        serde_json::to_string_pretty(self)
            .map_err(|error| ProjectError::Malformed(format!("no se pudo serializar: {error}")))
    }

    /// Lee el manifiesto y comprueba su versión.
    pub fn from_json(text: &str) -> Result<Self, ProjectError> {
        let manifest: ProjectManifest = serde_json::from_str(text)
            .map_err(|error| ProjectError::Malformed(format!("JSON no válido: {error}")))?;
        manifest.check_version()?;
        Ok(manifest)
    }

    fn check_version(&self) -> Result<(), ProjectError> {
        if self.version == PROJECT_VERSION {
            Ok(())
        } else {
            Err(ProjectError::Malformed(format!(
                "versión de proyecto {} no soportada (se esperaba {PROJECT_VERSION})",
                self.version
            )))
        }
    }
}

/// Tipo de entrada del árbol, por extensión (las carpetas van aparte).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProjectFileKind {
    Folder,
    Scene,
    Image,
    Model,
    Other,
}

impl ProjectFileKind {
    /// Clasifica un archivo por su extensión (sin tocar el disco).
    pub fn from_path(path: &Path) -> Self {
        match path
            .extension()
            .and_then(|extension| extension.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("gng") => ProjectFileKind::Scene,
            Some("png" | "jpg" | "jpeg") => ProjectFileKind::Image,
            Some("glb" | "gltf") => ProjectFileKind::Model,
            _ => ProjectFileKind::Other,
        }
    }
}

/// Una entrada del árbol del Explorador. `path` es relativa a la raíz
/// del proyecto (la raíz misma es la cadena vacía).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectEntry {
    pub path: PathBuf,
    pub name: String,
    pub kind: ProjectFileKind,
    pub children: Vec<ProjectEntry>,
}

impl ProjectEntry {
    pub fn is_folder(&self) -> bool {
        self.kind == ProjectFileKind::Folder
    }

    /// Busca una entrada por ruta relativa en todo el subárbol.
    pub fn find(&self, path: &Path) -> Option<&ProjectEntry> {
        if self.path == path {
            return Some(self);
        }
        self.children.iter().find_map(|child| child.find(path))
    }
}

/// Proyecto abierto: la carpeta raíz y su manifiesto validado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    root: PathBuf,
    manifest: ProjectManifest,
}

impl Project {
    /// Crea un proyecto nuevo en `root`: la carpeta, la subcarpeta
    /// `scenes/` y el manifiesto. Falla si ya hay un proyecto ahí (no
    /// se pisa un manifiesto existente).
    pub fn create(root: &Path, name: impl Into<String>) -> Result<Self, ProjectError> {
        let manifest_path = root.join(PROJECT_MANIFEST);
        if manifest_path.exists() {
            return Err(ProjectError::Malformed(format!(
                "ya hay un proyecto en {} (existe {})",
                root.display(),
                manifest_path.display()
            )));
        }
        std::fs::create_dir_all(root.join("scenes")).map_err(|error| {
            ProjectError::Io(format!("no se pudo crear {}: {error}", root.display()))
        })?;
        let manifest = ProjectManifest::new(name);
        std::fs::write(&manifest_path, manifest.to_json()?).map_err(|error| {
            ProjectError::Io(format!(
                "no se pudo escribir {}: {error}",
                manifest_path.display()
            ))
        })?;
        Ok(Self {
            root: root.to_path_buf(),
            manifest,
        })
    }

    /// Abre el proyecto de `root` leyendo y validando su manifiesto.
    pub fn open(root: &Path) -> Result<Self, ProjectError> {
        let manifest_path = root.join(PROJECT_MANIFEST);
        let text = std::fs::read_to_string(&manifest_path).map_err(|error| {
            ProjectError::Malformed(format!(
                "no se pudo leer {}: {error} (¿es una carpeta de proyecto?)",
                manifest_path.display()
            ))
        })?;
        Ok(Self {
            root: root.to_path_buf(),
            manifest: ProjectManifest::from_json(&text)?,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn manifest(&self) -> &ProjectManifest {
        &self.manifest
    }

    /// Nombre visible del proyecto (el del manifiesto).
    pub fn name(&self) -> &str {
        &self.manifest.name
    }

    /// Ruta absoluta de una ruta relativa al proyecto.
    pub fn absolute(&self, relative: &Path) -> PathBuf {
        self.root.join(relative)
    }

    /// Ruta relativa al proyecto de una ruta absoluta dentro de él
    /// (para mostrar en la UI). Fuera del proyecto se devuelve tal cual.
    pub fn relative(&self, path: &Path) -> PathBuf {
        path.strip_prefix(&self.root)
            .map(Path::to_path_buf)
            .unwrap_or_else(|_| path.to_path_buf())
    }

    /// Escanea la carpeta del proyecto en un árbol para el Explorador
    /// (sin el manifiesto, que es el propio proyecto).
    /// Nunca falla: las entradas ilegibles o sin nombre UTF-8 se saltan y
    /// el escaneo está acotado en profundidad.
    pub fn scan(&self) -> ProjectEntry {
        let mut root = ProjectEntry {
            path: PathBuf::new(),
            name: self
                .root
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default()
                .to_string(),
            kind: ProjectFileKind::Folder,
            children: Vec::new(),
        };
        scan_dir(&self.root, &mut root, 0);
        root
    }
}

fn scan_dir(dir: &Path, entry: &mut ProjectEntry, depth: usize) {
    if depth >= MAX_SCAN_DEPTH {
        return;
    }
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    let mut children: Vec<ProjectEntry> = Vec::new();
    for item in read.flatten() {
        let path = item.path();
        let Some(name) = item.file_name().to_str().map(str::to_string) else {
            continue;
        };
        let relative = entry.path.join(&name);
        let is_dir = item.file_type().map(|kind| kind.is_dir()).unwrap_or(false);
        if !is_dir && name == PROJECT_MANIFEST {
            // El manifiesto ES el proyecto: no se lista como archivo.
            continue;
        }
        if is_dir {
            if SKIPPED_DIRS
                .iter()
                .any(|skipped| name.eq_ignore_ascii_case(skipped))
            {
                continue;
            }
            let mut child = ProjectEntry {
                path: relative,
                name,
                kind: ProjectFileKind::Folder,
                children: Vec::new(),
            };
            scan_dir(&path, &mut child, depth + 1);
            children.push(child);
        } else {
            children.push(ProjectEntry {
                path: relative,
                name,
                kind: ProjectFileKind::from_path(&path),
                children: Vec::new(),
            });
        }
    }
    // Carpetas primero y luego alfabético sin distinguir mayúsculas: orden
    // estable y legible, como un explorador de archivos.
    children.sort_by(|a, b| {
        b.is_folder()
            .cmp(&a.is_folder())
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    entry.children = children;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Carpeta temporal única por test, borrada al terminar.
    fn temp_project_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gng_proj_{}_{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn create_then_open_roundtrips_the_manifest() {
        let dir = temp_project_dir("create");
        let project = Project::create(&dir, "Mi proyecto").expect("crear");
        assert_eq!(project.name(), "Mi proyecto");
        assert!(dir.join(PROJECT_MANIFEST).is_file());
        assert!(dir.join("scenes").is_dir());

        let opened = Project::open(&dir).expect("abrir");
        assert_eq!(opened, project);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn create_refuses_to_overwrite_an_existing_project() {
        let dir = temp_project_dir("overwrite");
        Project::create(&dir, "Uno").expect("crear");
        let error = Project::create(&dir, "Dos").expect_err("no debe pisar");
        assert!(matches!(error, ProjectError::Malformed(_)));
        assert_eq!(Project::open(&dir).expect("abrir").name(), "Uno");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn open_without_manifest_fails() {
        let dir = temp_project_dir("missing");
        std::fs::create_dir_all(&dir).expect("crear carpeta");
        let error = Project::open(&dir).expect_err("sin manifiesto no es proyecto");
        assert!(matches!(error, ProjectError::Malformed(_)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn manifest_json_rejects_unknown_version() {
        let error =
            ProjectManifest::from_json(r#"{"name": "x", "version": 99}"#).expect_err("versión");
        assert!(matches!(error, ProjectError::Malformed(_)));
        assert!(error.to_string().contains("versión"));
    }

    #[test]
    fn scan_lists_everything_folders_first_and_typed() {
        let dir = temp_project_dir("scan");
        let project = Project::create(&dir, "Escaneo").expect("crear");
        std::fs::create_dir_all(dir.join("scenes/sub")).expect("subcarpeta");
        std::fs::write(dir.join("scenes/sub/zeta.gng"), "{}").expect("escena");
        std::fs::write(dir.join("b.png"), "x").expect("imagen");
        std::fs::write(dir.join("a.gng"), "{}").expect("escena");
        std::fs::write(dir.join("modelo.glb"), "x").expect("modelo");
        std::fs::write(dir.join("notas.txt"), "x").expect("otro");

        let tree = project.scan();
        assert!(tree.is_folder());
        let names: Vec<&str> = tree
            .children
            .iter()
            .map(|child| child.name.as_str())
            .collect();
        // Carpetas primero (scenes), luego archivos alfabéticos.
        assert_eq!(
            names,
            ["scenes", "a.gng", "b.png", "modelo.glb", "notas.txt"]
        );

        let scenes = tree
            .children
            .iter()
            .find(|c| c.name == "scenes")
            .expect("scenes");
        assert_eq!(scenes.kind, ProjectFileKind::Folder);
        let sub = scenes
            .children
            .iter()
            .find(|c| c.name == "sub")
            .expect("sub");
        let zeta = sub
            .children
            .iter()
            .find(|c| c.name == "zeta.gng")
            .expect("zeta");
        assert_eq!(zeta.kind, ProjectFileKind::Scene);
        assert_eq!(zeta.path, Path::new("scenes/sub/zeta.gng"));

        assert_eq!(
            tree.find(Path::new("b.png")).map(|e| e.kind),
            Some(ProjectFileKind::Image)
        );
        assert_eq!(
            tree.find(Path::new("modelo.glb")).map(|e| e.kind),
            Some(ProjectFileKind::Model)
        );
        assert_eq!(
            tree.find(Path::new("notas.txt")).map(|e| e.kind),
            Some(ProjectFileKind::Other)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scan_skips_build_and_repo_folders() {
        let dir = temp_project_dir("skip");
        let project = Project::create(&dir, "Saltos").expect("crear");
        for skipped in SKIPPED_DIRS {
            std::fs::create_dir_all(dir.join(skipped)).expect("carpeta ruidosa");
            std::fs::write(dir.join(skipped).join("ruido.gng"), "{}").expect("archivo");
        }
        let tree = project.scan();
        for skipped in SKIPPED_DIRS {
            assert!(
                tree.children.iter().all(|child| child.name != skipped),
                "{skipped} no debe aparecer"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn relative_and_absolute_roundtrip() {
        let dir = temp_project_dir("paths");
        let project = Project::create(&dir, "Rutas").expect("crear");
        let relative = Path::new("scenes/principal.gng");
        assert_eq!(project.relative(&project.absolute(relative)), relative);
    }
}
