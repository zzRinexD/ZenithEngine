//! Proyecto del editor: una carpeta con manifiesto `project.zenproj`.
//!
//! La escena (`.zen`) es solo los datos del mundo; el proyecto es la
//! carpeta que la contiene junto con sus assets y subcarpetas. Este
//! módulo es puro (sin egui ni ventana): crear/abrir el proyecto,
//! validar el manifiesto y escanear el árbol real de archivos que
//! pinta el Explorador.

use std::path::{Path, PathBuf};

pub use gn_project::{
    DEFAULT_GAME_HEIGHT, DEFAULT_GAME_WIDTH, GameConfig, GameWindowMode, PROJECT_MANIFEST,
    PROJECT_VERSION, ProjectManifest, WindowMode, ZEN_CONFIG, ZenConfig,
};

/// Profundidad máxima del escaneo del Explorador: un proyecto colgado
/// de una carpeta enorme no puede congelar el editor.
pub const MAX_SCAN_DEPTH: usize = 16;

/// Carpetas que el Explorador nunca recorre (ruido de build/repos).
pub const SKIPPED_DIRS: [&str; 3] = [".git", "target", "node_modules"];

/// Carpetas que se aseguran dentro de `assets/`: modelos, texturas,
/// scripts y audio. Se crean si faltan al crear o abrir un proyecto.
pub const ASSET_DIRS: [&str; 4] = ["models", "textures", "scripts", "audio"];

/// Error del proyecto: siempre con el motivo en texto.
#[derive(Debug, Clone, PartialEq)]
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

/// Tipo de entrada del árbol, por extensión (las carpetas van aparte).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProjectFileKind {
    Folder,
    Scene,
    Image,
    Model,
    Script,
    Audio,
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
            Some("zen") => ProjectFileKind::Scene,
            Some("png" | "jpg" | "jpeg" | "webp" | "tga") => ProjectFileKind::Image,
            // Formatos estándar de malla; la extensión ya viene en minúsculas.
            Some("glb" | "gltf" | "obj" | "fbx" | "stl" | "dae") => ProjectFileKind::Model,
            Some("rs" | "lua" | "js" | "wgsl") => ProjectFileKind::Script,
            Some("wav" | "mp3" | "ogg") => ProjectFileKind::Audio,
            _ => ProjectFileKind::Other,
        }
    }
}

/// Una entrada del árbol del Explorador. `path` es relativa a la raíz
/// del proyecto (la raíz misma es la cadena vacía).
#[derive(Debug, Clone, PartialEq)]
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

    /// Rutas relativas de los modelos cargables del subárbol, en el orden
    /// del Explorador (es la lista que ofrece el componente Mesh).
    pub fn loadable_models(&self) -> Vec<PathBuf> {
        let mut models = Vec::new();
        self.collect_loadable_models(&mut models);
        models
    }

    fn collect_loadable_models(&self, out: &mut Vec<PathBuf>) {
        if self.kind == ProjectFileKind::Model && is_loadable_model(&self.path) {
            out.push(self.path.clone());
        }
        for child in &self.children {
            child.collect_loadable_models(out);
        }
    }

    /// Rutas relativas de las imágenes del subárbol, en el orden del
    /// Explorador (es la lista que ofrece el componente Texture).
    pub fn loadable_images(&self) -> Vec<PathBuf> {
        let mut images = Vec::new();
        self.collect_loadable_images(&mut images);
        images
    }

    fn collect_loadable_images(&self, out: &mut Vec<PathBuf>) {
        if self.kind == ProjectFileKind::Image {
            out.push(self.path.clone());
        }
        for child in &self.children {
            child.collect_loadable_images(out);
        }
    }

    /// Rutas relativas de los scripts `.lua` del subárbol, en el orden del
    /// Explorador (es la lista que ofrece el componente Script).
    pub fn loadable_scripts(&self) -> Vec<PathBuf> {
        let mut scripts = Vec::new();
        self.collect_loadable_scripts(&mut scripts);
        scripts
    }

    fn collect_loadable_scripts(&self, out: &mut Vec<PathBuf>) {
        if self.kind == ProjectFileKind::Script && is_lua_path(&self.path) {
            out.push(self.path.clone());
        }
        for child in &self.children {
            child.collect_loadable_scripts(out);
        }
    }
}

/// ¿Es un modelo que el motor sabe cargar hoy? Todos los formatos de
/// modelo se listan en el Explorador, pero solo glTF/GLB tienen loader
/// en `gn-assets` (sin distinguir mayúsculas).
pub fn is_loadable_model(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|extension| extension.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("glb" | "gltf")
    )
}

/// ¿La extensión es de imagen soportada (por el Explorador y el
/// decodificador de `gn-assets`)? Sin distinguir mayúsculas.
pub fn is_image_path(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|extension| extension.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("png" | "jpg" | "jpeg" | "webp" | "tga")
    )
}

/// ¿Es un script Lua (`.lua`)? Sin distinguir mayúsculas. Es lo que aceptan
/// el componente Script y el soltado de archivos sobre la Jerarquía.
pub fn is_lua_path(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|extension| extension.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("lua")
    )
}

/// Proyecto abierto: la carpeta raíz y su manifiesto validado.
#[derive(Debug, Clone, PartialEq)]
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
        Self::ensure_layout(root)?;
        let manifest = ProjectManifest::new(name);
        std::fs::write(
            &manifest_path,
            manifest.to_json().map_err(ProjectError::Malformed)?,
        )
        .map_err(|error| {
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

    /// Abre el proyecto de `root` leyendo y validando su manifiesto, y
    /// asegura su estructura de carpetas (scenes y assets con sus
    /// subcarpetas) por si falta alguna.
    pub fn open(root: &Path) -> Result<Self, ProjectError> {
        let manifest_path = root.join(PROJECT_MANIFEST);
        let text = std::fs::read_to_string(&manifest_path).map_err(|error| {
            ProjectError::Malformed(format!(
                "no se pudo leer {}: {error} (¿es una carpeta de proyecto?)",
                manifest_path.display()
            ))
        })?;
        let manifest = ProjectManifest::from_json(&text).map_err(ProjectError::Malformed)?;
        Self::ensure_layout(root)?;
        Ok(Self {
            root: root.to_path_buf(),
            manifest,
        })
    }

    /// Asegura la estructura de carpetas del proyecto: `scenes/` y
    /// `assets/` con `models`, `textures`, `scripts` y `audio`. Se llama
    /// al crear y al abrir: si el usuario borró alguna, vuelve a existir.
    fn ensure_layout(root: &Path) -> Result<(), ProjectError> {
        let assets = root.join("assets");
        let mut dirs = vec![root.join("scenes"), assets.clone()];
        dirs.extend(ASSET_DIRS.iter().map(|name| assets.join(name)));
        for dir in dirs {
            std::fs::create_dir_all(&dir).map_err(|error| {
                ProjectError::Io(format!("no se pudo crear {}: {error}", dir.display()))
            })?;
        }
        Ok(())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn manifest(&self) -> &ProjectManifest {
        &self.manifest
    }

    /// Escribe el manifiesto actual en disco (p. ej. antes de exportar).
    pub fn save_manifest(&self) -> Result<(), ProjectError> {
        let manifest_path = self.root.join(PROJECT_MANIFEST);
        std::fs::write(
            &manifest_path,
            self.manifest.to_json().map_err(ProjectError::Malformed)?,
        )
        .map_err(|error| {
            ProjectError::Io(format!(
                "no se pudo escribir {}: {error}",
                manifest_path.display()
            ))
        })
    }

    /// Guarda en el manifiesto del proyecto la opción de mostrar las
    /// formas de colisión (la elección vive con el proyecto, no con el
    /// editor). Solo escribe si cambió.
    pub fn set_show_colliders(&mut self, show: bool) -> Result<(), ProjectError> {
        if self.manifest.show_colliders == show {
            return Ok(());
        }
        self.manifest.show_colliders = show;
        let manifest_path = self.root.join(PROJECT_MANIFEST);
        std::fs::write(
            &manifest_path,
            self.manifest.to_json().map_err(ProjectError::Malformed)?,
        )
        .map_err(|error| {
            ProjectError::Io(format!(
                "no se pudo escribir {}: {error}",
                manifest_path.display()
            ))
        })
    }

    /// Escribe el manifiesto en disco (solo para persistir opciones).
    fn persist_manifest(&mut self) -> Result<(), ProjectError> {
        let manifest_path = self.root.join(PROJECT_MANIFEST);
        std::fs::write(
            &manifest_path,
            self.manifest.to_json().map_err(ProjectError::Malformed)?,
        )
        .map_err(|error| {
            ProjectError::Io(format!(
                "no se pudo escribir {}: {error}",
                manifest_path.display()
            ))
        })
    }

    /// Guarda en el manifiesto del proyecto la opción de mostrar la
    /// previsualización de UI (igual que las colisiones: la elección vive
    /// con el proyecto, no con el editor). Solo escribe si cambió.
    pub fn set_show_ui(&mut self, show: bool) -> Result<(), ProjectError> {
        if self.manifest.show_ui == show {
            return Ok(());
        }
        self.manifest.show_ui = show;
        self.persist_manifest()
    }

    /// Guarda en el manifiesto del proyecto la opción de mostrar la capa
    /// UI del juego durante PlayMode en el Viewport (igual que show_ui).
    pub fn set_show_play_ui(&mut self, show: bool) -> Result<(), ProjectError> {
        if self.manifest.show_play_ui == show {
            return Ok(());
        }
        self.manifest.show_play_ui = show;
        self.persist_manifest()
    }

    /// Guarda en el manifiesto del proyecto la opción de mostrar las
    /// entidades lógicas (cámaras, luces) en el Viewport (D140).
    pub fn set_show_logical_entities(&mut self, show: bool) -> Result<(), ProjectError> {
        if self.manifest.show_logical_entities == show {
            return Ok(());
        }
        self.manifest.show_logical_entities = show;
        self.persist_manifest()
    }

    /// Guarda en el manifiesto del proyecto la opción de mostrar la
    /// iluminación completa del mundo (D140).
    pub fn set_show_lighting(&mut self, show: bool) -> Result<(), ProjectError> {
        if self.manifest.show_lighting == show {
            return Ok(());
        }
        self.manifest.show_lighting = show;
        self.persist_manifest()
    }

    /// Guarda en el manifiesto del proyecto la opción de mostrar la
    /// rejilla del mundo (D140).
    pub fn set_show_grid(&mut self, show: bool) -> Result<(), ProjectError> {
        if self.manifest.show_grid == show {
            return Ok(());
        }
        self.manifest.show_grid = show;
        self.persist_manifest()
    }

    pub fn set_viewport_aspect_ratio(
        &mut self,
        ratio: gn_project::ViewportAspectRatio,
    ) -> Result<(), ProjectError> {
        if self.manifest.viewport_aspect_ratio == ratio {
            return Ok(());
        }
        self.manifest.viewport_aspect_ratio = ratio;
        self.persist_manifest()
    }

    pub fn set_camera_speed(&mut self, speed: f32) -> Result<(), ProjectError> {
        if self.manifest.camera_speed == speed {
            return Ok(());
        }
        self.manifest.camera_speed = speed;
        self.persist_manifest()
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

/// Nombre de escena libre dentro de `dir`: «{base}.zen», «{base} 2.zen»…
/// La extensión sale del formato de escena del editor.
pub fn unique_scene_path(dir: &Path, base: &str) -> PathBuf {
    let extension = crate::scene_io::SCENE_EXTENSION;
    let first = dir.join(format!("{base}.{extension}"));
    if !first.exists() {
        return first;
    }
    let mut suffix = 2u32;
    loop {
        let candidate = dir.join(format!("{base} {suffix}.{extension}"));
        if !candidate.exists() {
            return candidate;
        }
        suffix += 1;
    }
}

/// Crea una escena vacía (`.zen` válido, versión actual, sin entidades).
pub fn create_empty_scene(path: &Path) -> Result<(), ProjectError> {
    let scene = gn_scene::World::new().to_scene(None);
    let json = scene
        .to_json()
        .map_err(|error| ProjectError::Malformed(error.to_string()))?;
    std::fs::write(path, json)
        .map_err(|error| ProjectError::Io(format!("no se pudo crear {}: {error}", path.display())))
}

/// Sanea un nombre de archivo escrito por el usuario: recorta espacios,
/// rechaza vacío/`.`/`..` y sustituye separadores y caracteres prohibidos
/// en Windows por `_` (nunca puede escapar de su carpeta).
pub fn sanitize_file_name(name: &str) -> Option<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return None;
    }
    let cleaned: String = trimmed
        .chars()
        .map(|character| match character {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            control if control.is_control() => '_',
            other => other,
        })
        .collect();
    // Windows no admite nombres terminados en punto o espacio.
    let cleaned = cleaned.trim_end_matches(['.', ' ']);
    (!cleaned.is_empty()).then(|| cleaned.to_string())
}

/// Ruta destino al renombrar `from` a `new_name`: misma carpeta, nombre
/// saneado y la extensión original conservada si no se escribió otra.
/// Falla con nombre inválido o si el destino ya existe.
pub fn renamed_entry_path(from: &Path, new_name: &str) -> Result<PathBuf, ProjectError> {
    let mut name = sanitize_file_name(new_name).ok_or_else(|| {
        ProjectError::Malformed("el nombre no puede estar vacío ni ser . o ..".into())
    })?;
    if from.extension().is_some() && Path::new(&name).extension().is_none() {
        if let Some(extension) = from.extension().and_then(|extension| extension.to_str()) {
            name = format!("{name}.{extension}");
        }
    }
    let parent = from.parent().unwrap_or_else(|| Path::new(""));
    let target = parent.join(name);
    if target != from && target.exists() {
        return Err(ProjectError::Malformed(format!(
            "ya existe {}",
            target.display()
        )));
    }
    Ok(target)
}

/// Renombra una entrada dentro del proyecto.
pub fn rename_entry(from: &Path, to: &Path) -> Result<(), ProjectError> {
    std::fs::rename(from, to).map_err(|error| {
        ProjectError::Io(format!(
            "no se pudo renombrar {} a {}: {error}",
            from.display(),
            to.display()
        ))
    })
}

/// Borra un archivo o una carpeta con todo su contenido.
pub fn delete_entry(path: &Path) -> Result<(), ProjectError> {
    let result = if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
    result.map_err(|error| {
        ProjectError::Io(format!("no se pudo eliminar {}: {error}", path.display()))
    })
}

/// Importa `source` (archivo o carpeta entera, de forma recursiva)
/// dentro de `target_dir` sin pisar nada: si el nombre ya existe se
/// añade « (1)», « (2)»… antes de la extensión. Devuelve las rutas
/// destino de nivel superior.
pub fn import_path(source: &Path, target_dir: &Path) -> Result<Vec<PathBuf>, ProjectError> {
    let name = source
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            ProjectError::Malformed(format!("ruta sin nombre válido: {}", source.display()))
        })?;
    // Copiar una carpeta dentro de sí misma o de un descendiente no termina.
    if source.is_dir() && target_dir.starts_with(source) {
        return Err(ProjectError::Malformed(format!(
            "no se puede importar {} dentro de sí misma",
            source.display()
        )));
    }
    std::fs::create_dir_all(target_dir).map_err(|error| {
        ProjectError::Io(format!(
            "no se pudo crear {}: {error}",
            target_dir.display()
        ))
    })?;
    let destination = unique_child_path(target_dir, name);
    if source.is_dir() {
        copy_dir(source, &destination)?;
    } else {
        std::fs::copy(source, &destination).map_err(|error| {
            ProjectError::Io(format!(
                "no se pudo copiar {} a {}: {error}",
                source.display(),
                destination.display()
            ))
        })?;
    }
    Ok(vec![destination])
}

/// Ruta libre dentro de `dir` para `name`: el nombre tal cual o, si ya
/// existe, «modelo (1).glb», «modelo (2).glb»… (nunca pisa).
fn unique_child_path(dir: &Path, name: &str) -> PathBuf {
    let candidate = dir.join(name);
    if !candidate.exists() {
        return candidate;
    }
    let path = Path::new(name);
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or(name);
    let extension = path.extension().and_then(|extension| extension.to_str());
    let mut suffix = 1u32;
    loop {
        let file_name = match extension {
            Some(extension) => format!("{stem} ({suffix}).{extension}"),
            None => format!("{stem} ({suffix})"),
        };
        let candidate = dir.join(file_name);
        if !candidate.exists() {
            return candidate;
        }
        suffix += 1;
    }
}

/// Copia recursiva de una carpeta (los enlaces simbólicos se tratan como
/// sus entradas: no se sigue el ciclo, `read_dir` los lista como archivo).
fn copy_dir(from: &Path, to: &Path) -> Result<(), ProjectError> {
    std::fs::create_dir_all(to)
        .map_err(|error| ProjectError::Io(format!("no se pudo crear {}: {error}", to.display())))?;
    let entries = std::fs::read_dir(from).map_err(|error| {
        ProjectError::Io(format!("no se pudo leer {}: {error}", from.display()))
    })?;
    for entry in entries.flatten() {
        let source = entry.path();
        let destination = to.join(entry.file_name());
        if source.is_dir() {
            copy_dir(&source, &destination)?;
        } else {
            std::fs::copy(&source, &destination).map_err(|error| {
                ProjectError::Io(format!(
                    "no se pudo copiar {} a {}: {error}",
                    source.display(),
                    destination.display()
                ))
            })?;
        }
    }
    Ok(())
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

    /// La opción de mostrar colisiones se guarda en el manifiesto del
    /// proyecto y vuelve al abrirlo; los manifiestos viejos sin el campo
    /// cargan con el valor por defecto.
    #[test]
    fn show_colliders_setting_lives_in_the_project_manifest() {
        let dir = temp_project_dir("settings");
        let mut project = Project::create(&dir, "Opciones").expect("crear");
        assert!(
            !project.manifest().show_colliders,
            "por defecto, desactivado"
        );
        project.set_show_colliders(true).expect("guardar");
        let reopened = Project::open(&dir).expect("abrir");
        assert!(
            reopened.manifest().show_colliders,
            "la elección se conserva"
        );
        let mut reopened = reopened;
        reopened.set_show_colliders(false).expect("guardar");
        assert!(
            !Project::open(&dir)
                .expect("abrir")
                .manifest()
                .show_colliders
        );

        // Manifiesto anterior sin el campo: carga con el valor por defecto.
        std::fs::write(
            dir.join(PROJECT_MANIFEST),
            r#"{"name": "Viejo", "version": 1}"#,
        )
        .expect("manifiesto viejo");
        let old = Project::open(&dir).expect("abrir viejo");
        assert!(!old.manifest().show_colliders);
        assert!(old.manifest().show_ui, "la UI nace visible por defecto");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// «Mostrar UI» se guarda en el manifiesto y vuelve al abrir; un
    /// manifiesto viejo sin el campo carga con true.
    #[test]
    fn show_ui_setting_lives_in_the_project_manifest() {
        let dir = temp_project_dir("show_ui");
        let mut project = Project::create(&dir, "Opciones").expect("crear");
        assert!(project.manifest().show_ui, "por defecto, activado");
        project.set_show_ui(false).expect("guardar");
        let reopened = Project::open(&dir).expect("abrir");
        assert!(!reopened.manifest().show_ui, "la elección se conserva");
        let mut reopened = reopened;
        reopened.set_show_ui(true).expect("guardar");
        assert!(Project::open(&dir).expect("abrir").manifest().show_ui);

        std::fs::write(
            dir.join(PROJECT_MANIFEST),
            r#"{"name": "Viejo", "version": 1}"#,
        )
        .expect("manifiesto viejo");
        let old = Project::open(&dir).expect("abrir viejo");
        assert!(old.manifest().show_ui);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn create_makes_the_asset_layout() {
        let dir = temp_project_dir("layout");
        Project::create(&dir, "Assets").expect("crear");
        assert!(dir.join("scenes").is_dir());
        assert!(dir.join("assets").is_dir());
        for name in ASSET_DIRS {
            assert!(
                dir.join("assets").join(name).is_dir(),
                "falta assets/{name}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn open_restores_missing_asset_folders() {
        let dir = temp_project_dir("layout_restore");
        Project::create(&dir, "Assets").expect("crear");
        std::fs::remove_dir_all(dir.join("assets/audio")).expect("borrar audio");
        std::fs::remove_dir_all(dir.join("scenes")).expect("borrar scenes");
        Project::open(&dir).expect("abrir");
        assert!(dir.join("scenes").is_dir(), "scenes vuelve");
        assert!(dir.join("assets/audio").is_dir(), "assets/audio vuelve");
        for name in ASSET_DIRS {
            assert!(dir.join("assets").join(name).is_dir());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_kind_by_extension() {
        let cases = [
            ("nivel.zen", ProjectFileKind::Scene),
            ("foto.png", ProjectFileKind::Image),
            ("cubo.glb", ProjectFileKind::Model),
            ("escena.GLTF", ProjectFileKind::Model),
            ("malla.obj", ProjectFileKind::Model),
            ("rig.fbx", ProjectFileKind::Model),
            ("pieza.stl", ProjectFileKind::Model),
            ("collada.dae", ProjectFileKind::Model),
            ("jugador.rs", ProjectFileKind::Script),
            ("pasos.wav", ProjectFileKind::Audio),
            ("notas.txt", ProjectFileKind::Other),
        ];
        for (name, expected) in cases {
            assert_eq!(
                ProjectFileKind::from_path(Path::new(name)),
                expected,
                "{name}"
            );
        }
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
        assert!(error.contains("versión"), "{error}");
    }

    #[test]
    fn scan_lists_everything_folders_first_and_typed() {
        let dir = temp_project_dir("scan");
        let project = Project::create(&dir, "Escaneo").expect("crear");
        std::fs::create_dir_all(dir.join("scenes/sub")).expect("subcarpeta");
        std::fs::write(dir.join("scenes/sub/zeta.zen"), "{}").expect("escena");
        std::fs::write(dir.join("b.png"), "x").expect("imagen");
        std::fs::write(dir.join("a.zen"), "{}").expect("escena");
        std::fs::write(dir.join("modelo.glb"), "x").expect("modelo");
        std::fs::write(dir.join("notas.txt"), "x").expect("otro");

        let tree = project.scan();
        assert!(tree.is_folder());
        let names: Vec<&str> = tree
            .children
            .iter()
            .map(|child| child.name.as_str())
            .collect();
        // Carpetas primero (assets y scenes), luego archivos alfabéticos.
        assert_eq!(
            names,
            [
                "assets",
                "scenes",
                "a.zen",
                "b.png",
                "modelo.glb",
                "notas.txt"
            ]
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
            .find(|c| c.name == "zeta.zen")
            .expect("zeta");
        assert_eq!(zeta.kind, ProjectFileKind::Scene);
        assert_eq!(zeta.path, Path::new("scenes/sub/zeta.zen"));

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
            std::fs::write(dir.join(skipped).join("ruido.zen"), "{}").expect("archivo");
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
    fn loadable_models_only_lists_gltf_and_glb() {
        let dir = temp_project_dir("models");
        let project = Project::create(&dir, "Modelos").expect("crear");
        std::fs::create_dir_all(dir.join("assets/models")).expect("carpeta");
        for name in ["a.glb", "b.GLTF", "c.obj", "d.fbx", "e.png"] {
            std::fs::write(dir.join("assets/models").join(name), "x").expect("archivo");
        }
        let models = project.scan().loadable_models();
        let names: Vec<String> = models
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["a.glb", "b.GLTF"], "solo los cargables, en orden");
        assert!(is_loadable_model(Path::new("x.GLB")));
        assert!(!is_loadable_model(Path::new("x.obj")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn relative_and_absolute_roundtrip() {
        let dir = temp_project_dir("paths");
        let project = Project::create(&dir, "Rutas").expect("crear");
        let relative = Path::new("scenes/principal.zen");
        assert_eq!(project.relative(&project.absolute(relative)), relative);
    }

    #[test]
    fn unique_scene_path_avoids_collisions() {
        let dir = temp_project_dir("unique");
        std::fs::create_dir_all(&dir).expect("carpeta");
        let first = unique_scene_path(&dir, "Nueva escena");
        assert_eq!(first.file_name().unwrap(), "Nueva escena.zen");
        std::fs::write(&first, "{}").expect("crear la primera");
        let second = unique_scene_path(&dir, "Nueva escena");
        assert_eq!(second.file_name().unwrap(), "Nueva escena 2.zen");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn create_empty_scene_writes_a_valid_scene() {
        let dir = temp_project_dir("empty_scene");
        std::fs::create_dir_all(&dir).expect("carpeta");
        let path = dir.join("vacia.zen");
        create_empty_scene(&path).expect("crear escena");
        let scene = gn_scene::SceneFile::from_json(&std::fs::read_to_string(&path).expect("leer"))
            .expect("escena válida");
        assert_eq!(scene.version, gn_scene::SCENE_VERSION);
        assert!(scene.entities.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn renamed_entry_path_sanitizes_and_keeps_extension() {
        let dir = temp_project_dir("rename");
        std::fs::create_dir_all(&dir).expect("carpeta");
        let from = dir.join("escena.zen");
        std::fs::write(&from, "{}").expect("archivo");

        assert_eq!(
            renamed_entry_path(&from, "otra").expect("renombrar"),
            dir.join("otra.zen"),
            "conserva la extensión si no se escribió otra"
        );
        assert_eq!(
            renamed_entry_path(&from, "a/b:c").expect("saneado"),
            dir.join("a_b_c.zen"),
            "los caracteres prohibidos se sustituyen"
        );
        assert!(
            renamed_entry_path(&from, "  ").is_err(),
            "un nombre vacío no vale"
        );
        std::fs::write(dir.join("ocupada.zen"), "{}").expect("otro archivo");
        assert!(
            renamed_entry_path(&from, "ocupada.zen").is_err(),
            "no se pisa un archivo existente"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rename_and_delete_entries_on_disk() {
        let dir = temp_project_dir("fs_ops");
        std::fs::create_dir_all(dir.join("carpeta")).expect("carpeta");
        let from = dir.join("vieja.zen");
        std::fs::write(&from, "{}").expect("archivo");
        let to = dir.join("nueva.zen");
        rename_entry(&from, &to).expect("renombrar");
        assert!(!from.exists() && to.exists());

        std::fs::write(dir.join("carpeta/dentro.zen"), "{}").expect("dentro");
        delete_entry(&to).expect("borrar archivo");
        assert!(!to.exists());
        delete_entry(&dir.join("carpeta")).expect("borrar carpeta");
        assert!(!dir.join("carpeta").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_copies_files_and_renames_collisions() {
        let dir = temp_project_dir("import");
        let target = dir.join("scenes");
        std::fs::create_dir_all(&target).expect("carpeta");
        let source = dir.join("modelo.gltf");
        std::fs::write(&source, "uno").expect("origen");

        let first = import_path(&source, &target).expect("importar");
        assert_eq!(first, vec![target.join("modelo.gltf")]);
        assert_eq!(std::fs::read_to_string(&first[0]).expect("leer"), "uno");
        assert!(source.exists(), "el origen se copia, no se mueve");

        let second = import_path(&source, &target).expect("importar otra vez");
        assert_eq!(second, vec![target.join("modelo (1).gltf")]);
        let third = import_path(&source, &target).expect("importar otra vez");
        assert_eq!(third, vec![target.join("modelo (2).gltf")]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_copies_folders_recursively_and_refuses_into_itself() {
        let dir = temp_project_dir("import_dir");
        let source = dir.join("pack");
        std::fs::create_dir_all(source.join("sub")).expect("origen");
        std::fs::write(source.join("a.txt"), "a").expect("archivo");
        std::fs::write(source.join("sub/b.txt"), "b").expect("archivo");
        let target = dir.join("assets");
        std::fs::create_dir_all(&target).expect("destino");

        let imported = import_path(&source, &target).expect("importar carpeta");
        assert_eq!(imported, vec![target.join("pack")]);
        assert_eq!(
            std::fs::read_to_string(target.join("pack/sub/b.txt")).expect("leer"),
            "b",
            "las subcarpetas se copian"
        );

        // La segunda importación del mismo pack no pisa la primera.
        let second = import_path(&source, &target).expect("importar otra vez");
        assert_eq!(second, vec![target.join("pack (1)")]);

        // Importar una carpeta dentro de sí misma es un error claro.
        let error = import_path(&source, &source.join("sub")).expect_err("dentro de sí misma");
        assert!(matches!(error, ProjectError::Malformed(_)));
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn image_kinds_cover_webp_and_tga() {
        for name in ["a.png", "b.JPG", "c.jpeg", "d.webp", "e.TGA"] {
            assert_eq!(
                ProjectFileKind::from_path(Path::new(name)),
                ProjectFileKind::Image,
                "{name}"
            );
            assert!(is_image_path(Path::new(name)), "{name}");
        }
        assert!(!is_image_path(Path::new("a.glb")));
    }

    #[test]
    fn loadable_images_lists_the_image_files() {
        let dir = temp_project_dir("images");
        let project = Project::create(&dir, "Imágenes").expect("crear");
        std::fs::create_dir_all(dir.join("assets/textures")).expect("carpeta");
        for name in ["a.png", "b.webp", "c.glb"] {
            std::fs::write(dir.join("assets/textures").join(name), "x").expect("archivo");
        }
        let images = project.scan().loadable_images();
        let names: Vec<String> = images
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["a.png", "b.webp"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
