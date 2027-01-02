//! Runtime standalone: carga un proyecto exportado y ejecuta su juego sin el
//! editor.
//!
//! Un juego exportado es una carpeta con el ejecutable, `game.zenproj` (el
//! manifiesto con la configuración de ventana) y las carpetas `scenes/` y
//! `assets/`. [`load_project`] localiza el manifiesto y la escena inicial;
//! [`GameSession`] lleva el bucle del juego (scripts, física y audio) sobre la
//! copia cargada del mundo.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gn_assets::{load_gltf_from_bytes, load_image_from_bytes};
use gn_log::{debug, info, warn};
use gn_math::{EulerRot, Quat, Vec3};
use gn_project::{AssetSource, GameConfig, GameWindowMode, PROJECT_MANIFEST, ProjectManifest};

/// Proyecto de juego localizado: raíz, manifiesto y escena inicial.
#[derive(Debug, Clone)]
pub struct GameProject {
    pub root: PathBuf,
    pub manifest: ProjectManifest,
    pub scene: PathBuf,
    /// Configuración del juego (zen.config) si está disponible.
    pub zen_config: Option<gn_project::ZenConfig>,
    /// Fuente de assets: `.zpak` en memoria o carpetas abiertas en disco.
    pub asset_source: AssetSource,
}

impl GameProject {
    /// Configuración de ventana: prioriza zen.config si existe.
    pub fn window_config(&self) -> GameConfig {
        if let Some(cfg) = &self.zen_config {
            let window = match cfg.window_mode {
                gn_project::WindowMode::Maximized => GameWindowMode::Maximized,
                gn_project::WindowMode::Fullscreen
                | gn_project::WindowMode::BorderlessFullscreen => GameWindowMode::Fullscreen,
                _ => GameWindowMode::Window1280x720,
            };
            return GameConfig {
                window,
                scene: cfg.start_scene.clone(),
                pbr_enabled: true,
            };
        }
        self.manifest.game.clone().unwrap_or_default()
    }
}

/// D137: núcleo puro del título: nombre de la escena desde el JSON del
/// `.zen` (`name`, o vacío) o el nombre del archivo sin extensión.
pub fn scene_title_from(scene_text: &str, scene_path: &Path) -> String {
    let fallback = scene_path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("")
        .to_string();
    let scene_name = gn_scene::SceneFile::from_json(scene_text)
        .ok()
        .map(|scene| scene.name.trim().to_string())
        .filter(|name| !name.is_empty());
    scene_name.unwrap_or(fallback)
}

/// D137: título de ventana a partir del nombre de la escena cargada
/// (`.zen` con campo `name`, o el nombre del archivo sin extensión si está
/// vacío) en lugar del nombre interno del proyecto (`.zenproj`).
pub fn scene_window_title(project: &GameProject) -> String {
    let text = project
        .asset_source
        .read_text(project.scene.to_str().unwrap_or_default())
        .unwrap_or_default();
    scene_title_from(&text, &project.scene)
}

/// Título inicial de la ventana del juego: prioriza `zen.config.window_title`
/// si no está vacío y cae al nombre de la escena cargada en caso contrario.
pub fn initial_window_title(project: &GameProject) -> String {
    if let Some(config) = &project.zen_config {
        let title = config.window_title.trim();
        if !title.is_empty() {
            return title.to_string();
        }
    }
    scene_window_title(project)
}

/// Busca el manifiesto de un juego en `dir`: `game.zenproj`, luego
/// `project.zenproj`, luego el único `*.zenproj` que haya.
pub fn find_project_file(dir: &Path) -> Option<PathBuf> {
    for name in ["game.zenproj", PROJECT_MANIFEST] {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            (path.extension()? == "zenproj").then_some(path)
        })
        .collect();
    found.sort();
    if found.len() == 1 { found.pop() } else { None }
}

/// Carga un proyecto de juego desde una carpeta o desde su `.zenproj`.
pub fn load_project(path: &Path) -> Result<GameProject, String> {
    let root = if path.is_dir() {
        path.to_path_buf()
    } else {
        path.parent()
            .ok_or_else(|| format!("{} no tiene carpeta padre", path.display()))?
            .to_path_buf()
    };

    // ¿Hay un game.zpak junto al ejecutable/carpeta?
    let zpak_path = root.join("game.zpak");
    let zpak = if zpak_path.is_file() {
        gn_project::ZpakReader::open(&zpak_path).ok()
    } else {
        None
    };

    // zen.config: primero del .zpak, luego del disco.
    let zen_config = if let Some(z) = &zpak {
        z.read_text("zen.config")
            .and_then(|t| serde_json::from_str::<gn_project::ZenConfig>(&t).ok())
    } else {
        gn_project::ZenConfig::load(&root).and_then(|result| result.ok())
    };

    let manifest_path = if path.is_dir() {
        find_project_file(path).ok_or_else(|| {
            format!(
                "no hay ningún .zenproj en {} (¿exportaste el juego?)",
                path.display()
            )
        })?
    } else {
        path.to_path_buf()
    };
    let text = std::fs::read_to_string(&manifest_path)
        .map_err(|error| format!("no se pudo leer {}: {error}", manifest_path.display()))?;
    let manifest = ProjectManifest::from_json(&text)?;

    // Escena inicial: zen.config.start_scene tiene prioridad.
    let scene_rel = zen_config
        .as_ref()
        .and_then(|c| c.start_scene.clone())
        .or_else(|| manifest.game.as_ref().and_then(|g| g.scene.clone()));
    let scene_rel_clone = scene_rel.clone();
    let asset_source = AssetSource::from_project_root(&root);
    let scene_path = match scene_rel {
        Some(relative) => root.join(relative),
        None => first_scene(&asset_source)?,
    };
    // Si la escena no está en disco, puede estar en el .zpak.
    let scene_exists =
        scene_path.is_file() || asset_source.exists(scene_rel_clone.as_deref().unwrap_or_default());
    if !scene_exists && scene_rel_clone.is_some() {
        return Err(format!(
            "la escena inicial {} no existe",
            scene_path.display()
        ));
    }
    Ok(GameProject {
        root,
        manifest,
        scene: scene_path,
        zen_config,
        asset_source,
    })
}

/// Primera escena `.zen` de una carpeta (ordenada por nombre).
fn first_scene(asset_source: &AssetSource) -> Result<PathBuf, String> {
    // 1. Disco (carpeta abierta o caché materializada del .zpak).
    if let Some(root) = asset_source.root() {
        let dir = root.join("scenes");
        if dir.is_dir()
            && let Ok(entries) = std::fs::read_dir(&dir)
        {
            let mut scenes: Vec<PathBuf> = entries
                .filter_map(|entry| {
                    let path = entry.ok()?.path();
                    (path.extension()? == "zen").then_some(path)
                })
                .collect();
            scenes.sort();
            if let Some(first) = scenes.into_iter().next() {
                return Ok(first);
            }
        }
    }
    // 2. .zpak en memoria: listar entradas con prefijo scenes/ y extensión .zen.
    let mut scenes: Vec<String> = asset_source
        .entries()
        .iter()
        .filter_map(|entry| {
            let path = &entry.path;
            if path.starts_with("scenes/") && path.ends_with(".zen") {
                Some(path.clone())
            } else {
                None
            }
        })
        .collect();
    scenes.sort();
    if let Some(first) = scenes.into_iter().next() {
        return Ok(PathBuf::from(first));
    }
    Err("no hay ninguna escena .zen en el paquete".into())
}

/// Malla en CPU lista para subir a la GPU.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PreparedMesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
}

/// Textura en CPU (RGBA8) lista para subir a la GPU.
#[derive(Debug, Clone, PartialEq)]
pub struct PreparedMaterial {
    pub pixels: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// Material PBR de una pieza glTF resuelto en CPU, con su modelo compartido
/// para poder subir las texturas (albedo, normal, MR, emisiva, oclusión) tal
/// como hace el editor. No expone tipos del crate `gltf`.
#[derive(Debug, Clone, PartialEq)]
pub struct PreparedPbrMaterial {
    /// Modelo cargado (compartido entre piezas con `Rc`).
    pub model: std::rc::Rc<gn_assets::ModelData>,
    /// Datos del material de la pieza (factores y referencias de textura).
    pub material: gn_assets::MaterialData,
    /// Imagen base color de la pieza, para comprobar si el TextureSource la
    /// conserva (material PBR) o la sustituye por una textura simple.
    pub base_color_image: Option<usize>,
    /// Clave de caché del material (`ruta#pieza`).
    pub cache_key: String,
}

/// Recursos CPU resueltos de una entidad: malla visual (todas las
/// primitivas del modelo unidas), textura del componente Texture y malla de
/// colisión si el Collider es de forma Malla.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PreparedEntity {
    /// Clave de caché de la malla (`cube`, `model:ruta`...).
    pub mesh_key: Option<String>,
    pub mesh: Option<PreparedMesh>,
    /// Clave de caché del material (fuente de textura).
    pub material_key: Option<String>,
    pub material: Option<PreparedMaterial>,
    /// Material PBR completo de la pieza glTF, si corresponde.
    pub pbr_material: Option<PreparedPbrMaterial>,
    pub collision: Option<gn_physics::CollisionMesh>,
    /// Mapeo UV y modo de repetición de la textura.
    pub texture_mapping: gn_scene::TextureMapping,
    /// Textura comprimida (.ztex / BC1/BC3) si está disponible.
    pub compressed: Option<gn_core::compressed_texture::CompressedTextureData>,
}

/// Resuelve en CPU (sin GPU) lo que el runtime necesita de cada entidad:
/// mallas visuales completas, texturas y geometría de colliders de malla.
/// Es lo que sube luego a Vulkan y lo que comprueba `--validate`.
pub fn prepare_assets(
    asset_source: &AssetSource,
    world: &gn_scene::World,
    image_cache: &mut gn_assets::ImageCache,
) -> Result<HashMap<gn_scene::Entity, PreparedEntity>, String> {
    let mut prepared: HashMap<gn_scene::Entity, PreparedEntity> = HashMap::new();
    let mut model_cache: HashMap<String, Option<PreparedMesh>> = HashMap::new();
    let mut model_data_cache: HashMap<String, std::rc::Rc<gn_assets::ModelData>> = HashMap::new();
    for entity in world.entities() {
        let mut entry = PreparedEntity::default();
        if let Some(source) = world.mesh_source_of(entity) {
            let mesh = match &source {
                gn_scene::MeshSource::Model(relative) => {
                    if let Some(cached) = model_cache.get(relative) {
                        cached.clone()
                    } else {
                        let mesh = model_mesh(relative, asset_source, image_cache)?;
                        model_cache.insert(relative.clone(), mesh.clone());
                        mesh
                    }
                }
                gn_scene::MeshSource::ModelPiece { path, piece } => {
                    // El modelo se necesita también para resolver el material
                    // PBR de la pieza aunque la malla ya esté en caché.
                    if !model_data_cache.contains_key(path) {
                        let model = std::rc::Rc::new(load_model_data_runtime(
                            path,
                            asset_source,
                            image_cache,
                        )?);
                        model_data_cache.insert(path.clone(), model);
                    }
                    let model = model_data_cache
                        .get(path)
                        .cloned()
                        .ok_or_else(|| format!("modelo {path} no cacheado"))?;
                    let key = format!("{path}#{piece}");
                    if let Some(cached) = model_cache.get(&key) {
                        cached.clone()
                    } else {
                        let mesh = model_piece_mesh(&model, path, *piece)?;
                        model_cache.insert(key, mesh.clone());
                        mesh
                    }
                }
                primitive => primitive_mesh(primitive),
            };
            if let Some(mesh) = mesh {
                entry.mesh_key = Some(match &source {
                    gn_scene::MeshSource::Model(relative) => format!("model:{relative}"),
                    gn_scene::MeshSource::ModelPiece { path, piece } => {
                        format!("model:{path}#{piece}")
                    }
                    gn_scene::MeshSource::Cube => "cube".into(),
                    gn_scene::MeshSource::Sphere => "sphere".into(),
                    gn_scene::MeshSource::Capsule => "capsule".into(),
                    gn_scene::MeshSource::Plane => "plane".into(),
                    gn_scene::MeshSource::Unassigned => "unassigned".into(),
                });
                // Collider de forma Malla: misma geometría que el editor.
                if world
                    .collider_of(entity)
                    .is_some_and(|collider| collider.shape == gn_scene::ColliderShape::Mesh)
                {
                    entry.collision = Some(gn_physics::CollisionMesh {
                        vertices: mesh.positions.clone(),
                        indices: mesh
                            .indices
                            .chunks_exact(3)
                            .map(|triangle| [triangle[0], triangle[1], triangle[2]])
                            .collect(),
                    });
                }
                entry.mesh = Some(mesh);
            }
        }
        if let Some(texture) = world.texture_source_of(entity) {
            match texture {
                gn_scene::TextureSource::Unassigned => {}
                gn_scene::TextureSource::Image(relative) => {
                    let ztex_path = std::path::Path::new(relative.as_str())
                        .with_extension("ztex")
                        .to_string_lossy()
                        .replace('\\', "/");
                    entry.texture_mapping = world.texture_mapping_of(entity).unwrap_or_default();
                    if asset_source.exists(&ztex_path)
                        && let Some(raw) = asset_source.read(&ztex_path)
                        && let Ok(compressed) = gn_assets::ztex_from_bytes(&raw)
                    {
                        entry.compressed = Some(compressed);
                        entry.material_key = Some(format!("ztex:{ztex_path}"));
                    } else {
                        let Some(raw) = asset_source.read(relative.as_str()) else {
                            return Err(format!("textura {relative} no encontrada en el paquete"));
                        };
                        let image = load_image_from_bytes(&raw)
                            .map_err(|error| format!("textura {relative}: {error}"))?;
                        if let Some(compressed) =
                            gn_assets::compress_image(&image.pixels, image.width, image.height)
                        {
                            entry.compressed = Some(compressed);
                            entry.material_key = Some(format!("image:{relative}"));
                        } else {
                            entry.material_key = Some(format!("image:{relative}"));
                            entry.material = Some(PreparedMaterial {
                                pixels: image.pixels,
                                width: image.width,
                                height: image.height,
                            });
                        }
                    }
                }
                gn_scene::TextureSource::Model(relative) => {
                    let Some(raw) = asset_source.read(relative.as_str()) else {
                        return Err(format!("modelo {relative} no encontrado en el paquete"));
                    };
                    let base = asset_source.root().map(|root| {
                        root.join(
                            Path::new(relative.as_str())
                                .parent()
                                .unwrap_or(Path::new("")),
                        )
                    });
                    let model = load_gltf_from_bytes(&raw, image_cache, base.as_deref())
                        .map_err(|error| format!("textura {relative}: {error}"))?;
                    if let Some(index) = model
                        .materials
                        .iter()
                        .find_map(|material| material.base_color_texture)
                        && let Some(image) = model.images.get(index)
                    {
                        entry.material_key = Some(format!("model:{relative}:{index}"));
                        entry.material = Some(PreparedMaterial {
                            pixels: image.pixels.clone(),
                            width: image.width,
                            height: image.height,
                        });
                        entry.texture_mapping =
                            world.texture_mapping_of(entity).unwrap_or_default();
                        if let Some(compressed) =
                            gn_assets::compress_image(&image.pixels, image.width, image.height)
                        {
                            entry.compressed = Some(compressed);
                            entry.material = None;
                            entry.material_key = Some(format!("model:{relative}:{index}"));
                        }
                    }
                }
                gn_scene::TextureSource::ModelImage {
                    path: relative,
                    image: image_index,
                } => {
                    if !model_data_cache.contains_key(&relative) {
                        let model = std::rc::Rc::new(load_model_data_runtime(
                            &relative,
                            asset_source,
                            image_cache,
                        )?);
                        model_data_cache.insert(relative.clone(), model);
                    }
                    let model = model_data_cache
                        .get(&relative)
                        .cloned()
                        .ok_or_else(|| format!("modelo {relative} no cacheado"))?;
                    if let Some(image) = model.images.get(image_index) {
                        entry.texture_mapping =
                            world.texture_mapping_of(entity).unwrap_or_default();
                        entry.material_key = Some(format!("model:{relative}:{image_index}"));
                        if let Some(compressed) =
                            gn_assets::compress_image(&image.pixels, image.width, image.height)
                        {
                            entry.compressed = Some(compressed);
                            entry.material = None;
                        } else {
                            entry.material = Some(PreparedMaterial {
                                pixels: image.pixels.clone(),
                                width: image.width,
                                height: image.height,
                            });
                        }
                    }
                }
            }
        }
        // Material PBR de la pieza glTF: se conserva si el TextureSource es
        // su imagen base original (o no hay textura) con mapeo por defecto;
        // cualquier otra textura lo sustituye, igual que el editor.
        if let Some(gn_scene::MeshSource::ModelPiece { path, piece }) = world.mesh_source_of(entity)
            && let Some(model) = model_data_cache.get(&path).cloned()
            && let Some(piece_data) = model.pieces.get(piece)
            && let Some(material) = model.piece_material(piece_data)
        {
            let texture = world.texture_source_of(entity);
            let mapping = world.texture_mapping_of(entity).unwrap_or_default();
            let keeps_piece_material = match texture {
                None | Some(gn_scene::TextureSource::Unassigned) => true,
                Some(gn_scene::TextureSource::ModelImage {
                    path: tex_path,
                    image,
                }) => {
                    tex_path == path
                        && Some(image) == piece_data.texture
                        && model.piece_texture(piece_data).is_some()
                        && mapping == gn_scene::TextureMapping::default()
                }
                Some(_) => false,
            };
            if keeps_piece_material {
                let material = material.clone();
                let base_color_image = piece_data.texture;
                entry.pbr_material = Some(PreparedPbrMaterial {
                    model,
                    material,
                    base_color_image,
                    cache_key: format!("{path}#{piece}"),
                });
            }
        }
        if entry.mesh.is_some()
            || entry.material.is_some()
            || entry.compressed.is_some()
            || entry.pbr_material.is_some()
            || entry.collision.is_some()
        {
            prepared.insert(entity, entry);
        }
    }
    Ok(prepared)
}

/// Malla en CPU de una primitiva del motor (None para Unassigned/Model).
fn primitive_mesh(source: &gn_scene::MeshSource) -> Option<PreparedMesh> {
    let (vertices, indices): (Vec<gn_rhi::Vertex>, Vec<u32>) = match source {
        gn_scene::MeshSource::Cube => (
            gn_rhi::cube_vertices().to_vec(),
            gn_rhi::cube_indices()
                .iter()
                .map(|index| u32::from(*index))
                .collect(),
        ),
        gn_scene::MeshSource::Plane => {
            let (vertices, indices) = gn_rhi::plane_mesh(1.0, 1.0, 1.0, 1.0)?;
            (vertices, indices.into_iter().map(u32::from).collect())
        }
        gn_scene::MeshSource::Sphere => gn_rhi::sphere_mesh(0.5, 24, 16)?,
        gn_scene::MeshSource::Capsule => gn_rhi::capsule_mesh(
            gn_scene::Collider::CAPSULE_RADIUS,
            gn_scene::Collider::CAPSULE_HALF_HEIGHT,
            24,
            8,
        )?,
        gn_scene::MeshSource::Unassigned
        | gn_scene::MeshSource::Model(_)
        | gn_scene::MeshSource::ModelPiece { .. } => return None,
    };
    Some(PreparedMesh {
        positions: vertices.iter().map(|vertex| vertex.position).collect(),
        normals: vertices.iter().map(|vertex| vertex.normal).collect(),
        uvs: vertices.iter().map(|vertex| vertex.uv).collect(),
        indices,
    })
}

/// Carga los datos parseados de un modelo desde el paquete o carpeta de
/// assets (compartido por piezas e imágenes embebidas).
fn load_model_data_runtime(
    relative: &str,
    asset_source: &AssetSource,
    image_cache: &mut gn_assets::ImageCache,
) -> Result<gn_assets::ModelData, String> {
    let Some(raw) = asset_source.read(relative) else {
        return Err(format!("modelo {relative} no encontrado en el paquete"));
    };
    let base = asset_source
        .root()
        .map(|root| root.join(Path::new(relative).parent().unwrap_or(Path::new(""))));
    load_gltf_from_bytes(&raw, image_cache, base.as_deref())
        .map_err(|error| format!("modelo {relative}: {error}"))
}

/// Malla en CPU de una pieza concreta de un modelo, en su espacio local de
/// nodo (la transform vive en el Transform de la entidad).
fn model_piece_mesh(
    model: &gn_assets::ModelData,
    relative: &str,
    piece_index: usize,
) -> Result<Option<PreparedMesh>, String> {
    let piece = model
        .pieces
        .get(piece_index)
        .ok_or_else(|| format!("pieza {piece_index} no encontrada en el modelo {relative}"))?;
    let primitive = model.primitives.get(piece.primitive).ok_or_else(|| {
        format!(
            "primitiva {} no encontrada en el modelo {relative}",
            piece.primitive
        )
    })?;
    if primitive.positions.is_empty() {
        return Ok(None);
    }
    Ok(Some(PreparedMesh {
        positions: primitive.positions.clone(),
        normals: primitive.normals.clone(),
        uvs: primitive.uvs.clone(),
        indices: primitive.indices.clone(),
    }))
}

/// Malla en CPU de un modelo glTF/GLB con TODAS sus primitivas unidas en una
/// sola (los índices se desplazan por primitiva), como hace el editor.
fn model_mesh(
    relative: &str,
    asset_source: &AssetSource,
    image_cache: &mut gn_assets::ImageCache,
) -> Result<Option<PreparedMesh>, String> {
    let model = load_model_data_runtime(relative, asset_source, image_cache)?;
    let mut mesh = PreparedMesh::default();
    for (primitive_index, primitive) in model.primitives.iter().enumerate() {
        // La geometría del modelo está en espacio local de su nodo: el legado
        // de una sola entidad hornea aquí la transform global de cada primitiva.
        let world = model.primitive_world_matrix(primitive_index);
        let normal_matrix = world.inverse().transpose();
        let base = mesh.positions.len() as u32;
        mesh.positions
            .extend(primitive.positions.iter().map(|position| {
                world
                    .transform_point3(gn_math::Vec3::from(*position))
                    .to_array()
            }));
        mesh.normals.extend(primitive.normals.iter().map(|normal| {
            normal_matrix
                .transform_vector3(gn_math::Vec3::from(*normal))
                .normalize_or_zero()
                .to_array()
        }));
        mesh.uvs.extend_from_slice(&primitive.uvs);
        mesh.indices
            .extend(primitive.indices.iter().map(|index| index + base));
    }
    if mesh.positions.is_empty() {
        return Ok(None);
    }
    Ok(Some(mesh))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Validation {
    /// Nombre del proyecto.
    pub name: String,
    /// Escena inicial cargada.
    pub scene: PathBuf,
    /// Entidades de la escena.
    pub entities: usize,
    /// Componentes Script de la escena.
    pub scripts: usize,
    /// Mallas visuales resueltas.
    pub meshes: usize,
    /// Materiales con textura resueltos.
    pub textures: usize,
    /// Colliders de forma Malla con geometría lista.
    pub collision_meshes: usize,
}

/// Carga el manifiesto y la escena inicial y comprueba que es un juego
/// válido, resolviendo en CPU sus mallas, texturas y colliders de malla sin
/// abrir ventana ni tocar la GPU.
pub fn validate(project: &GameProject) -> Result<Validation, String> {
    let text = project
        .asset_source
        .read_text(project.scene.to_str().unwrap_or_default())
        .ok_or_else(|| format!("no se pudo leer {}", project.scene.display()))?;
    let scene = gn_scene::SceneFile::from_json(&text).map_err(|error| error.to_string())?;
    let world = gn_scene::World::from_scene(&scene).map_err(|error| error.to_string())?;
    let scripts = world
        .entities()
        .into_iter()
        .map(|entity| world.scripts_of(entity).len())
        .sum();
    let mut image_cache = gn_assets::ImageCache::new(2);
    let prepared = prepare_assets(&project.asset_source, &world, &mut image_cache)?;
    let meshes = prepared
        .values()
        .filter(|entry| entry.mesh.is_some())
        .count();
    let textures = prepared
        .values()
        .filter(|entry| entry.material.is_some() || entry.compressed.is_some())
        .count();
    let collision_meshes = prepared
        .values()
        .filter(|entry| entry.collision.is_some())
        .count();
    Ok(Validation {
        name: project.manifest.name.clone(),
        scene: project.scene.clone(),
        entities: world.entities().len(),
        scripts,
        meshes,
        textures,
        collision_meshes,
    })
}

/// Grados por eje `[X, Y, Z]` (orden YXZ) de un cuaternión.
pub fn quat_to_degrees(rotation: Quat) -> [f32; 3] {
    let (yaw, pitch, roll) = rotation.to_euler(EulerRot::YXZ);
    [pitch.to_degrees(), yaw.to_degrees(), roll.to_degrees()]
}

/// Cuaternión (orden YXZ) de unos ángulos en grados `[X, Y, Z]`.
pub fn quat_from_degrees(angles: [f32; 3]) -> Quat {
    Quat::from_euler(
        EulerRot::YXZ,
        angles[1].to_radians(),
        angles[0].to_radians(),
        angles[2].to_radians(),
    )
}

/// Nombre canónico de una tecla para la API Lua (subconjunto del que usa el
/// editor: letras, dígitos, Space, Shift, Control, flechas y edición).
pub fn key_name(key: winit::keyboard::KeyCode) -> Option<&'static str> {
    use winit::keyboard::KeyCode as K;
    Some(match key {
        K::KeyA => "A",
        K::KeyB => "B",
        K::KeyC => "C",
        K::KeyD => "D",
        K::KeyE => "E",
        K::KeyF => "F",
        K::KeyG => "G",
        K::KeyH => "H",
        K::KeyI => "I",
        K::KeyJ => "J",
        K::KeyK => "K",
        K::KeyL => "L",
        K::KeyM => "M",
        K::KeyN => "N",
        K::KeyO => "O",
        K::KeyP => "P",
        K::KeyQ => "Q",
        K::KeyR => "R",
        K::KeyS => "S",
        K::KeyT => "T",
        K::KeyU => "U",
        K::KeyV => "V",
        K::KeyW => "W",
        K::KeyX => "X",
        K::KeyY => "Y",
        K::KeyZ => "Z",
        K::Digit0 => "0",
        K::Digit1 => "1",
        K::Digit2 => "2",
        K::Digit3 => "3",
        K::Digit4 => "4",
        K::Digit5 => "5",
        K::Digit6 => "6",
        K::Digit7 => "7",
        K::Digit8 => "8",
        K::Digit9 => "9",
        K::Space => "Space",
        K::ShiftLeft | K::ShiftRight => "Shift",
        K::ControlLeft | K::ControlRight => "Control",
        K::ArrowUp => "Up",
        K::ArrowDown => "Down",
        K::ArrowLeft => "Left",
        K::ArrowRight => "Right",
        K::Enter => "Enter",
        K::Escape => "Escape",
        K::Tab => "Tab",
        K::Backspace => "Backspace",
        _ => return None,
    })
}

/// Foto de entrada para los scripts desde el estado de la ventana: teclas
/// mantenidas y recién pulsadas, ejes de movimiento y delta del ratón.
pub fn input_snapshot(
    keys: &std::collections::HashSet<winit::keyboard::KeyCode>,
    previous: &std::collections::HashSet<winit::keyboard::KeyCode>,
    mouse_delta: (f32, f32),
) -> gn_script::InputSnapshot {
    let mut snapshot = gn_script::InputSnapshot::default();
    for key in keys {
        if let Some(name) = key_name(*key) {
            snapshot.keys_down.insert(name.to_string());
            if !previous.contains(key) {
                snapshot.keys_just_pressed.insert(name.to_string());
            }
        }
    }
    let down = |name: &str| snapshot.keys_down.contains(name);
    let axis = |positive: bool, negative: bool| match (positive, negative) {
        (true, false) => 1.0,
        (false, true) => -1.0,
        _ => 0.0,
    };
    snapshot.horizontal = axis(down("D") || down("Right"), down("A") || down("Left"));
    snapshot.vertical = axis(down("W") || down("Up"), down("S") || down("Down"));
    snapshot.mouse_delta = [mouse_delta.0, mouse_delta.1];
    snapshot
}

/// Estado del puntero del runtime entre frames, en el espacio de la UI:
/// píxeles físicos de la ventana, el mismo que usan `World::set_ui_viewport`
/// y el renderer. El cursor solo alimenta el hit-test mientras está dentro
/// de la ventana (como en el modo Play del editor, que lo descarta fuera del
/// rectángulo del Viewport).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PointerState {
    position: (f32, f32),
    inside: bool,
}

impl PointerState {
    /// El cursor se movió a `position` (píxeles físicos). Devuelve el delta
    /// desde la posición anterior, o cero al entrar en la ventana para no
    /// arrastrar un salto desde la última posición conocida.
    pub fn moved_to(&mut self, position: (f32, f32)) -> (f32, f32) {
        let delta = if self.inside {
            (position.0 - self.position.0, position.1 - self.position.1)
        } else {
            (0.0, 0.0)
        };
        self.position = position;
        self.inside = true;
        delta
    }

    /// El cursor salió de la ventana (CursorLeft o pérdida de foco).
    pub fn left(&mut self) {
        self.inside = false;
    }

    /// Acumula un delta relativo (cursor bloqueado por Lua) y marca el
    /// cursor dentro: con el cursor capturado, CursorMoved no informa del
    /// movimiento real y la posición se reconstruye con el delta crudo.
    pub fn accumulate(&mut self, delta: (f32, f32)) {
        self.position.0 += delta.0;
        self.position.1 += delta.1;
        self.inside = true;
    }

    /// Posición para el hit-test de la UI, o `None` si el cursor no está
    /// sobre la ventana.
    pub fn cursor(&self) -> Option<[f32; 2]> {
        self.inside.then_some([self.position.0, self.position.1])
    }
}

/// Sesión de juego del runtime: mundo cargado, scripts, física y audio.
pub struct GameSession {
    pub world: gn_scene::World,
    pub physics: Option<gn_physics::PhysicsSimulation>,
    pub scripts: gn_script::ScriptManager,
    pub audio: gn_audio::AudioEngine,
    /// Raíz del proyecto (rutas relativas de audio y scripts).
    pub asset_root: PathBuf,
    /// Fuente de assets del juego (`.zpak` en memoria o carpetas en disco).
    #[allow(dead_code)]
    pub asset_source: AssetSource,
    /// Tiempo de juego acumulado.
    pub elapsed: f64,
    /// Entrada del frame (el runtime la rellena desde la ventana).
    pub input: gn_script::InputSnapshot,
    /// Estado de hover/pulsación de la UI entre frames (D128).
    ui_input: gn_scene::UiInputState,
    /// ¿Sigue el juego en marcha? `game.quit()` lo pone a `false`.
    pub running: bool,
    /// Último error de script (se muestra en la consola).
    pub last_script_error: Option<String>,
    /// Tamaño de pantalla para proyectar la UI incidental (D154).
    pub viewport_size: (u32, u32),
    accumulator: f32,
    fixed_steps: u64,
    audio_handles: HashMap<u64, u64>,
    /// Mallas de colisión de los Collider de forma Malla.
    collision_meshes: HashMap<gn_scene::Entity, gn_physics::CollisionMesh>,
    /// Entidad UI con foco de teclado (D133).
    focused_ui: Option<gn_scene::Entity>,
    /// Hover/pulsación de la UI diegética 3D entre frames (D134).
    diegetic_hovered: Option<gn_scene::Entity>,
    diegetic_pressed: Option<gn_scene::Entity>,
    /// Estado del cursor capturado (D135).
    pub cursor_locked: bool,
    /// Estado de visibilidad del cursor (D135).
    pub cursor_visible: bool,
}

impl GameSession {
    /// Prepara la sesión sobre un mundo ya cargado y resuelto: crea la
    /// simulación, las máquinas de Lua de cada componente Script y el motor
    /// de audio. `collision_meshes` lleva la geometría de los Collider de
    /// forma Malla (como en el editor).
    pub fn with_collision_meshes(
        root: PathBuf,
        asset_source: AssetSource,
        world: gn_scene::World,
        collision_meshes: HashMap<gn_scene::Entity, gn_physics::CollisionMesh>,
    ) -> Self {
        let physics = Some(gn_physics::PhysicsSimulation::from_world(
            &world,
            &collision_meshes,
        ));
        let mut scripts = gn_script::ScriptManager::new();
        for entity in world.entities() {
            for entry in world.scripts_of(entity) {
                if entry.path.trim().is_empty() {
                    continue;
                }
                let source = match asset_source.read_text(&entry.path) {
                    Some(source) => source,
                    None => {
                        warn!("runtime: no se pudo leer el script {}", entry.path);
                        continue;
                    }
                };
                let mut vars: std::collections::BTreeMap<String, gn_script::ScriptValue> = entry
                    .vars
                    .iter()
                    .map(|(name, value)| {
                        let value = match value {
                            gn_scene::ScriptVarValue::Number(number) => {
                                gn_script::ScriptValue::Number(*number)
                            }
                            gn_scene::ScriptVarValue::Boolean(boolean) => {
                                gn_script::ScriptValue::Boolean(*boolean)
                            }
                            gn_scene::ScriptVarValue::String(text) => {
                                gn_script::ScriptValue::String(text.clone())
                            }
                        };
                        (name.clone(), value)
                    })
                    .collect();
                // La UI arranca con su capa y presencia reales (D128/D133).
                if let Some(ui) = world.ui_of(entity) {
                    vars.entry("layer".into())
                        .or_insert(gn_script::ScriptValue::Number(f64::from(ui.layer)));
                    vars.entry("presence".into())
                        .or_insert(gn_script::ScriptValue::String(
                            match ui.presence {
                                gn_scene::UiPresence::Incidental => "incidental",
                                gn_scene::UiPresence::Diegetic => "diegetic",
                            }
                            .into(),
                        ));
                    if let Some(name) = ui.anchor.name() {
                        vars.entry("anchor".into())
                            .or_insert(gn_script::ScriptValue::String(name.into()));
                    }
                    vars.entry("dock".into())
                        .or_insert(gn_script::ScriptValue::String(ui.dock.as_str().into()));
                    vars.entry("tab_stop".into())
                        .or_insert(gn_script::ScriptValue::Boolean(ui.tab_stop));
                    vars.entry("tab_index".into())
                        .or_insert(gn_script::ScriptValue::Number(f64::from(ui.tab_index)));
                }
                scripts.add(gn_script::ScriptSpec {
                    entity: u64::from(entity.index()),
                    path: entry.path.clone(),
                    source,
                    vars,
                    ui: world.ui_of(entity).is_some(),
                });
            }
        }
        Self {
            world,
            physics,
            scripts,
            audio: gn_audio::AudioEngine::new(),
            asset_root: asset_source
                .root()
                .map(|path| path.to_path_buf())
                .unwrap_or_else(|| root.clone()),
            asset_source,
            elapsed: 0.0,
            input: gn_script::InputSnapshot::default(),
            ui_input: gn_scene::UiInputState::default(),
            running: true,
            last_script_error: None,
            accumulator: 0.0,
            fixed_steps: 0,
            audio_handles: HashMap::new(),
            collision_meshes,
            focused_ui: None,
            cursor_locked: false,
            cursor_visible: true,
            diegetic_hovered: None,
            diegetic_pressed: None,
            viewport_size: (0, 0),
        }
    }

    /// Fija la entrada del frame que verán los scripts.
    pub fn set_input(&mut self, input: gn_script::InputSnapshot) {
        self.input = input;
    }

    /// Llama `start()` en todos los scripts (al arrancar el juego).
    pub fn start(&mut self) {
        let context = self.context(0.0);
        let reports = self.scripts.start(&context);
        self.handle_reports(reports);
    }

    /// Avanza un frame: eventos de UI, `update(dt)` y los pasos fijos.
    pub fn update(&mut self, dt: f32) {
        if !self.running {
            return;
        }
        self.update_ui_events();
        self.elapsed += f64::from(dt);
        let context = self.context(dt);
        let reports = self.scripts.update(&context);
        self.handle_reports(reports);
        self.accumulator += dt;
        let mut steps = 0;
        while self.accumulator >= gn_physics::FIXED_STEP && steps < 8 {
            self.fixed_update();
            self.accumulator -= gn_physics::FIXED_STEP;
            steps += 1;
        }
        if steps == 8 {
            self.accumulator = 0.0;
        }
    }

    /// Un paso fijo: `fixed_update(dt)`, física y eventos de colisión.
    pub fn fixed_update(&mut self) {
        let context = self.context(gn_physics::FIXED_STEP);
        let reports = self.scripts.fixed_update(&context);
        self.handle_reports(reports);
        let (enters, contact_exits, trigger_exits) = match &mut self.physics {
            Some(physics) => {
                physics.step(&mut self.world, gn_physics::FIXED_STEP);
                (
                    physics.drain_collision_events(),
                    physics.drain_collision_exits(),
                    physics.drain_trigger_exits(),
                )
            }
            None => (Vec::new(), Vec::new(), Vec::new()),
        };
        self.dispatch_collision_events(enters);
        self.dispatch_collision_exits(contact_exits, false);
        self.dispatch_collision_exits(trigger_exits, true);
        self.fixed_steps += 1;
    }

    /// Rectángulos de hit-test de las UI incidentales: geometría del mundo
    /// (`GlobalTransform2D` y tamaño), estado visual de los scripts
    /// (visible/enabled/layer) y orden jerárquico de dibujo (D128).
    fn ui_hit_rects(&self) -> Vec<gn_scene::UiHitRect> {
        let mut visuals: HashMap<gn_scene::Entity, gn_script::UiVisual> = HashMap::new();
        for (id, visual) in self.scripts.ui_visuals() {
            if let Some(entity) = self.entity_by_id(id) {
                visuals.insert(entity, visual);
            }
        }
        let order: HashMap<gn_scene::Entity, u32> = self
            .world
            .draw_order()
            .into_iter()
            .enumerate()
            .map(|(index, entity)| (entity, index as u32))
            .collect();
        let (vw, vh) = self.viewport_size;
        let area = (0.0f32, 0.0f32, vw as f32, vh as f32);
        let mut rects = Vec::new();
        for entity in self.world.entities() {
            let Some(ui) = self.world.ui_of(entity) else {
                continue;
            };
            if ui.presence != gn_scene::UiPresence::Incidental {
                continue;
            }
            let Some(global) = self.world.global_transform2d_of(entity) else {
                continue;
            };
            let visual = visuals.get(&entity);
            let clip_rect = self.world.ui_clip_rect(entity);
            rects.push(gn_scene::project_virtual_ui_to_screen(
                gn_scene::UiHitRect {
                    entity,
                    position: global.rect_center(),
                    size: global.size,
                    rotation: global.rotation,
                    layer: visual.map(|visual| visual.layer).unwrap_or(ui.layer),
                    order: order.get(&entity).copied().unwrap_or(0),
                    visible: visual.map(|visual| visual.visible).unwrap_or(true),
                    enabled: visual.map(|visual| visual.enabled).unwrap_or(true),
                    clip_rect,
                },
                area,
            ));
        }
        rects
    }

    /// Reparte los eventos de ratón de la UI a los scripts de cada entidad.
    fn update_ui_events(&mut self) {
        let rects = self.ui_hit_rects();
        let cursor = self.input.cursor.map(gn_math::Vec2::from);
        let events = self.ui_input.update(
            &rects,
            cursor,
            self.input.left_down,
            self.input.left_pressed,
            self.input.left_released,
        );
        if let Some(cursor_pos) = cursor {
            if rects.is_empty() {
                debug!(
                    "runtime: ratón UI: cursor en {:?} pero no hay rects de hit-test",
                    cursor_pos
                );
            } else if gn_scene::hit_test_ui(&rects, cursor_pos).is_none() {
                debug!(
                    "runtime: ratón UI: cursor en {:?} fuera de todos los rects de hit-test",
                    cursor_pos
                );
            }
        }
        for event in events {
            let (entity, ui_event) = match event {
                gn_scene::UiInputEvent::HoverEnter(entity) => {
                    (entity, gn_script::UiEvent::HoverEnter)
                }
                gn_scene::UiInputEvent::HoverExit(entity) => {
                    (entity, gn_script::UiEvent::HoverExit)
                }
                gn_scene::UiInputEvent::Pressed(entity) => (entity, gn_script::UiEvent::Pressed),
                gn_scene::UiInputEvent::Released(entity) => (entity, gn_script::UiEvent::Released),
                gn_scene::UiInputEvent::Click(entity) => (entity, gn_script::UiEvent::Click),
            };
            // D133: clic izquierdo otorga foco.
            if matches!(ui_event, gn_script::UiEvent::Pressed) {
                self.set_focus(Some(entity));
            }
            let context = self.context(0.0);
            let reports = self.scripts.event(
                u64::from(entity.index()),
                &gn_script::ScriptEvent::Ui(ui_event),
                &context,
            );
            self.handle_reports(reports);
        }
        // D134: UI diegética 3D — si la incidental no capturó el puntero,
        // rayo desde la cámara activa sobre paneles diegéticos (visible y
        // enabled, clip_rect, prioridad de capa y más cercano), con los
        // mismos eventos y consumo que el PlayMode del editor.
        let incidental_hit = cursor.and_then(|p| gn_scene::hit_test_ui(&rects, p));
        if incidental_hit.is_none() && cursor.is_some() {
            let mut visuals: std::collections::HashMap<gn_scene::Entity, gn_script::UiVisual> =
                std::collections::HashMap::new();
            for (id, visual) in self.scripts.ui_visuals() {
                if let Some(entity) = self.entity_by_id(id) {
                    visuals.insert(entity, visual);
                }
            }
            let mut best_entity: Option<gn_scene::Entity> = None;
            let mut best_layer: u32 = 0;
            let mut best_dist: f32 = f32::MAX;
            if let Some(cam_entity) = self.world.active_camera() {
                let Some(global) = self.world.global_transform_of(cam_entity) else {
                    return;
                };
                let cursor_px = cursor.unwrap();
                let camera = self.world.camera_of(cam_entity);
                let (origin, dir) = if let Some(camera) = camera {
                    camera.ray_from_cursor(
                        gn_math::Vec2::from(cursor_px),
                        self.world.ui_viewport(),
                        &global,
                    )
                } else {
                    let (_, rotation, translation) = global.to_scale_rotation_translation();
                    (
                        translation,
                        (rotation * gn_math::Vec3::NEG_Z).normalize_or_zero(),
                    )
                };
                for entity in self.world.draw_order() {
                    let Some(ui) = self.world.ui_of(entity) else {
                        continue;
                    };
                    if ui.presence != gn_scene::UiPresence::Diegetic {
                        continue;
                    }
                    let Some(g) = self.world.global_transform2d_of(entity) else {
                        continue;
                    };
                    let visual = visuals.get(&entity);
                    let visible = visual.map(|v| v.visible).unwrap_or(true);
                    let enabled = visual.map(|v| v.enabled).unwrap_or(true);
                    if !visible || !enabled {
                        continue;
                    }
                    let plane = self
                        .world
                        .transform2d_of(entity)
                        .map(|t| t.plane)
                        .unwrap_or_default()
                        .effective(ui.presence);
                    let Some(hit_pt) = gn_scene::ray_intersect_ui_plane(
                        plane, origin, dir, g.anchor, g.rotation, g.size, g.basis,
                    ) else {
                        continue;
                    };
                    if let Some(clip) = self.world.ui_clip_rect(entity) {
                        let (min, max) = clip;
                        if hit_pt.x < min.x
                            || hit_pt.y < min.y
                            || hit_pt.x > max.x
                            || hit_pt.y > max.y
                        {
                            continue;
                        }
                    }
                    let n = plane.normal();
                    let denom = dir.dot(n);
                    if denom.abs() < 1e-6 {
                        continue;
                    }
                    let t = (g.anchor - origin).dot(n) / denom;
                    if t < 0.0 {
                        continue;
                    }
                    let layer = visual
                        .filter(|v| v.layer_set)
                        .map(|v| v.layer)
                        .unwrap_or(ui.layer)
                        .max(1);
                    if best_entity.is_none()
                        || layer > best_layer
                        || (layer == best_layer && t < best_dist)
                    {
                        best_entity = Some(entity);
                        best_layer = layer;
                        best_dist = t;
                    }
                }
            }
            let new_hovered = best_entity;
            if new_hovered != self.diegetic_hovered {
                if let Some(prev) = self.diegetic_hovered {
                    let context = self.context(0.0);
                    let reports = self.scripts.event(
                        u64::from(prev.index()),
                        &gn_script::ScriptEvent::Ui(gn_script::UiEvent::HoverExit),
                        &context,
                    );
                    self.handle_reports(reports);
                }
                if let Some(cur) = new_hovered {
                    let context = self.context(0.0);
                    let reports = self.scripts.event(
                        u64::from(cur.index()),
                        &gn_script::ScriptEvent::Ui(gn_script::UiEvent::HoverEnter),
                        &context,
                    );
                    self.handle_reports(reports);
                }
                self.diegetic_hovered = new_hovered;
            }
            if self.input.left_pressed {
                if let Some(entity) = new_hovered {
                    self.diegetic_pressed = Some(entity);
                    self.set_focus(Some(entity));
                    let context = self.context(0.0);
                    let reports = self.scripts.event(
                        u64::from(entity.index()),
                        &gn_script::ScriptEvent::Ui(gn_script::UiEvent::Pressed),
                        &context,
                    );
                    self.handle_reports(reports);
                }
            }
            if self.input.left_released {
                if let Some(pressed) = self.diegetic_pressed.take() {
                    let context = self.context(0.0);
                    let reports = self.scripts.event(
                        u64::from(pressed.index()),
                        &gn_script::ScriptEvent::Ui(gn_script::UiEvent::Released),
                        &context,
                    );
                    self.handle_reports(reports);
                    if new_hovered == Some(pressed) {
                        let reports = self.scripts.event(
                            u64::from(pressed.index()),
                            &gn_script::ScriptEvent::Ui(gn_script::UiEvent::Click),
                            &context,
                        );
                        self.handle_reports(reports);
                    }
                }
            }
            if !self.input.left_down && self.diegetic_pressed.is_some() && !self.input.left_released
            {
                self.diegetic_pressed = None;
            }
        }
        self.update_ui_keyboard();
    }

    /// Rutas únicas de textura pedidas por las UI (para subirlas al atlas una
    /// sola vez por ruta).
    pub fn ui_texture_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = Vec::new();
        for (_, visual) in self.scripts.ui_visuals() {
            if let Some(key) = visual.texture
                && !key.is_empty()
                && !keys.contains(&key)
            {
                keys.push(key);
            }
        }
        keys
    }

    /// Aplica un cambio de foco pedido por script (D133): actualiza el foco
    /// y dispara `on_blur`/`on_focus` sin permitir recursión de foco.
    fn apply_focus_command(&mut self, target: gn_scene::Entity, focused: bool) {
        let next = if focused {
            Some(target)
        } else if self.focused_ui == Some(target) {
            None
        } else {
            self.focused_ui
        };
        self.set_focus(next);
    }

    fn ui_focus_candidates(&self) -> Vec<(gn_scene::Entity, i32, u32)> {
        let mut visuals: HashMap<gn_scene::Entity, gn_script::UiVisual> = HashMap::new();
        for (id, visual) in self.scripts.ui_visuals() {
            if let Some(entity) = self.entity_by_id(id) {
                visuals.insert(entity, visual);
            }
        }
        let mut candidates = Vec::new();
        for (order, entity) in self.world.draw_order().into_iter().enumerate() {
            let Some(ui) = self.world.ui_of(entity) else {
                continue;
            };
            if ui.presence != gn_scene::UiPresence::Incidental {
                continue;
            }
            let visual = visuals.get(&entity);
            let visible = visual.map(|value| value.visible).unwrap_or(true);
            let enabled = visual.map(|value| value.enabled).unwrap_or(true);
            let tab_stop = visual
                .and_then(|value| value.tab_stop)
                .unwrap_or(ui.tab_stop);
            let tab_index = visual.map(|value| value.tab_index).unwrap_or(ui.tab_index);
            if tab_stop && visible && enabled {
                candidates.push((entity, tab_index, order as u32));
            }
        }
        candidates.sort_by(|a, b| a.1.cmp(&b.1).then(a.2.cmp(&b.2)));
        candidates
    }

    fn ui_entity_is_focusable_active(&self, entity: gn_scene::Entity) -> bool {
        let Some(ui) = self.world.ui_of(entity) else {
            return false;
        };
        if ui.presence != gn_scene::UiPresence::Incidental {
            return false;
        }
        let mut visuals: HashMap<gn_scene::Entity, gn_script::UiVisual> = HashMap::new();
        for (id, visual) in self.scripts.ui_visuals() {
            if let Some(entry) = self.entity_by_id(id) {
                visuals.insert(entry, visual);
            }
        }
        let visual = visuals.get(&entity);
        let visible = visual.map(|value| value.visible).unwrap_or(true);
        let enabled = visual.map(|value| value.enabled).unwrap_or(true);
        visible && enabled
    }

    fn set_focus(&mut self, next: Option<gn_scene::Entity>) {
        let previous = self.focused_ui;
        if previous == next {
            return;
        }
        self.focused_ui = next;
        self.scripts
            .sync_ui_focus(next.map(|entity| u64::from(entity.index())));
        let mut reports = Vec::new();
        if let Some(old) = previous {
            let context = self.context(0.0);
            reports.extend(self.scripts.event(
                u64::from(old.index()),
                &gn_script::ScriptEvent::Ui(gn_script::UiEvent::Blur),
                &context,
            ));
        }
        if let Some(new) = next {
            let context = self.context(0.0);
            reports.extend(self.scripts.event(
                u64::from(new.index()),
                &gn_script::ScriptEvent::Ui(gn_script::UiEvent::Focus),
                &context,
            ));
        }
        // Evita recursión de foco desde callbacks de foco (D133).
        let mut commands = Vec::new();
        for report in reports {
            for log in report.logs {
                match log.level {
                    gn_script::LogLevel::Info => info!("[script] {}", log.message),
                    gn_script::LogLevel::Warn => warn!("[script] {}", log.message),
                    gn_script::LogLevel::Error => gn_log::error!("[script] {}", log.message),
                }
            }
            if let Some(error) = report.error {
                gn_log::error!("script: {error}");
                self.last_script_error = Some(error);
            }
            commands.extend(report.commands);
        }
        if !commands.is_empty() {
            let (_focus_cmds, other): (Vec<_>, Vec<_>) = commands
                .into_iter()
                .partition(|command| matches!(command, gn_script::HostCommand::SetUiFocus { .. }));
            if !other.is_empty() {
                self.apply_commands(other);
            }
        }
    }

    fn update_ui_keyboard(&mut self) {
        let tab_pressed = self.input.keys_just_pressed.contains("Tab");
        let enter_pressed = self.input.keys_just_pressed.contains("Enter");
        let space_pressed = self.input.keys_just_pressed.contains("Space");
        let shift = self.input.keys_down.contains("Shift");

        if tab_pressed {
            let candidates = self.ui_focus_candidates();
            if !candidates.is_empty() {
                let current = self.focused_ui;
                let current_index = current
                    .and_then(|entity| candidates.iter().position(|(item, _, _)| *item == entity));
                let next = if shift {
                    match current_index {
                        Some(0) | None => candidates.last().map(|(entity, _, _)| *entity),
                        Some(index) => Some(candidates[index - 1].0),
                    }
                } else {
                    match current_index {
                        Some(index) if index + 1 < candidates.len() => {
                            Some(candidates[index + 1].0)
                        }
                        _ => Some(candidates[0].0),
                    }
                };
                self.set_focus(next);
            }
        }

        if enter_pressed || space_pressed {
            if let Some(entity) = self.focused_ui {
                if self.ui_entity_is_focusable_active(entity) {
                    let context = self.context(0.0);
                    let reports = self.scripts.event(
                        u64::from(entity.index()),
                        &gn_script::ScriptEvent::Ui(gn_script::UiEvent::Click),
                        &context,
                    );
                    self.handle_reports(reports);
                }
            }
        }
    }

    /// Elementos visuales de UI en orden de dibujo (capa + jerarquía), listos
    /// para el renderer. Solo UI incidental en esta fase.
    pub fn ui_render_items(&self) -> Vec<gn_rhi::UiItem> {
        let i18n = gn_i18n::I18n::default();
        let mut visuals: HashMap<gn_scene::Entity, gn_script::UiVisual> = HashMap::new();
        for (id, visual) in self.scripts.ui_visuals() {
            if let Some(entity) = self.entity_by_id(id) {
                visuals.insert(entity, visual);
            }
        }
        let (vw, vh) = self.viewport_size;
        let area = (0.0f32, 0.0f32, vw as f32, vh as f32);
        self.world
            .draw_order()
            .into_iter()
            .enumerate()
            .filter_map(|(order, entity)| {
                let ui = self.world.ui_of(entity)?;
                if ui.presence != gn_scene::UiPresence::Incidental {
                    return None;
                }
                let global = self.world.global_transform2d_of(entity)?;
                let visual = visuals.get(&entity).cloned().unwrap_or_default();
                let text =
                    i18n.resolve_text(&visual.text, visual.text_key.as_deref().unwrap_or_default());
                let clip_rect = self
                    .world
                    .ui_clip_rect(entity)
                    .map(|(min, max)| [min.x, min.y, max.x, max.y]);
                Some(gn_rhi::ui2d::project_virtual_ui_to_screen(
                    gn_rhi::UiItem {
                        position: global.rect_center().to_array(),
                        size: global.size.to_array(),
                        rotation: global.rotation,
                        layer: if visual.layer_set {
                            visual.layer
                        } else {
                            ui.layer
                        }
                        .max(1),
                        order: order as u32,
                        clip_rect,
                        background_color: visual.background_color,
                        border_color: visual.border_color,
                        border_width: visual.border_width,
                        corner_radius: visual.corner_radius,
                        texture: visual.texture.clone(),
                        tint_color: visual.tint_color,
                        text,
                        font_size: visual.font_size,
                        color: visual.color,
                        alignment: match visual.alignment {
                            gn_script::UiAlignment::Left => gn_rhi::UiTextAlignment::Left,
                            gn_script::UiAlignment::Center => gn_rhi::UiTextAlignment::Center,
                            gn_script::UiAlignment::Right => gn_rhi::UiTextAlignment::Right,
                        },
                        visible: visual.visible,
                    },
                    area,
                ))
            })
            .collect()
    }

    /// Elementos diegéticos 3D listos para el renderer (D134).
    pub fn ui3d_items(&self) -> Vec<gn_rhi::Ui3dItem> {
        let i18n = gn_i18n::I18n::default();
        let mut visuals: std::collections::HashMap<gn_scene::Entity, gn_script::UiVisual> =
            std::collections::HashMap::new();
        for (id, visual) in self.scripts.ui_visuals() {
            if let Some(entity) = self.entity_by_id(id) {
                visuals.insert(entity, visual);
            }
        }
        let order: std::collections::HashMap<gn_scene::Entity, u32> = self
            .world
            .draw_order()
            .into_iter()
            .enumerate()
            .map(|(index, entity)| (entity, index as u32))
            .collect();
        let mut items = Vec::new();
        for entity in self.world.draw_order() {
            let Some(ui) = self.world.ui_of(entity) else {
                continue;
            };
            if ui.presence != gn_scene::UiPresence::Diegetic {
                continue;
            }
            let Some(global) = self.world.global_transform2d_of(entity) else {
                continue;
            };
            let visual = visuals.get(&entity).cloned().unwrap_or_default();
            let text =
                i18n.resolve_text(&visual.text, visual.text_key.as_deref().unwrap_or_default());
            let plane_source = self
                .world
                .transform2d_of(entity)
                .map(|t| t.plane)
                .unwrap_or_default();
            let plane = match plane_source.effective(ui.presence) {
                gn_scene::UiPlane::Xy => gn_rhi::UiPlaneKind::Xy,
                gn_scene::UiPlane::Xz => gn_rhi::UiPlaneKind::Xz,
                gn_scene::UiPlane::Zy => gn_rhi::UiPlaneKind::Zy,
            };
            let clip = self
                .world
                .ui_clip_rect(entity)
                .map(|(min, max)| (min.to_array(), max.to_array()));
            items.push(gn_rhi::Ui3dItem {
                position: global.position.to_array(),
                size: global.size.to_array(),
                rotation: global.rotation,
                layer: if visual.layer_set {
                    visual.layer
                } else {
                    ui.layer
                }
                .max(1),
                order: order.get(&entity).copied().unwrap_or(0),
                plane,
                anchor: global.anchor.to_array(),
                basis: global.basis,
                clip_rect: clip,
                background_color: visual.background_color,
                border_color: visual.border_color,
                border_width: visual.border_width,
                corner_radius: visual.corner_radius,
                texture: visual.texture.clone(),
                tint_color: visual.tint_color,
                text,
                font_size: visual.font_size,
                color: visual.color,
                alignment: match visual.alignment {
                    gn_script::UiAlignment::Left => gn_rhi::UiTextAlignment::Left,
                    gn_script::UiAlignment::Center => gn_rhi::UiTextAlignment::Center,
                    gn_script::UiAlignment::Right => gn_rhi::UiTextAlignment::Right,
                },
                visible: visual.visible,
            });
        }
        items
    }

    /// Foto del mundo que ven los scripts en esta llamada.
    fn context(&self, delta: f32) -> gn_script::FrameContext {
        gn_script::FrameContext {
            delta,
            elapsed: self.elapsed,
            input: self.input.clone(),
            entities: self
                .world
                .entities()
                .into_iter()
                .map(|entity| {
                    let global = self
                        .world
                        .world_transform_of(entity)
                        .or_else(|| self.world.transform_of(entity).map(|local| local.matrix()))
                        .unwrap_or(gn_math::Mat4::IDENTITY);
                    let (world_scale, rotation, translation) =
                        global.to_scale_rotation_translation();
                    let world_rotation = quat_to_degrees(rotation);
                    let forward = (rotation * Vec3::NEG_Z).normalize_or_zero().to_array();
                    let right = (rotation * Vec3::X).normalize_or_zero().to_array();
                    let up = (rotation * Vec3::Y).normalize_or_zero().to_array();
                    let scale = self
                        .world
                        .transform_of(entity)
                        .map(|local| local.scale)
                        .unwrap_or(Vec3::ONE);
                    gn_script::EntityState {
                        id: u64::from(entity.index()),
                        name: self.world.name_of(entity).unwrap_or_default(),
                        position: translation.to_array(),
                        rotation: world_rotation,
                        scale: scale.to_array(),
                        world_position: translation.to_array(),
                        world_rotation,
                        world_scale: world_scale.to_array(),
                        forward,
                        right,
                        up,
                        velocity: self
                            .physics
                            .as_ref()
                            .and_then(|physics| physics.body_velocity(entity))
                            .map(|velocity| velocity.to_array()),
                        collider: self.world.collider_of(entity).map(|collider| {
                            gn_script::ColliderState {
                                offset: collider.offset.to_array(),
                                scale: collider.scale.to_array(),
                                is_trigger: collider.is_trigger,
                            }
                        }),
                        light: self
                            .world
                            .light_of(entity)
                            .map(|light| gn_script::LightState {
                                color: light.color,
                                intensity: light.intensity,
                                range: (light.kind != gn_scene::LightKind::Directional)
                                    .then_some(light.range),
                            }),
                        physics: self.world.physics_of(entity).map(|physics| {
                            gn_script::PhysicsState {
                                use_gravity: physics.use_gravity,
                                mass: physics.mass,
                                pushable: physics.pushable,
                            }
                        }),
                        ui: self.world.ui_of(entity).map(|ui| gn_script::UiState {
                            presence: match ui.presence {
                                gn_scene::UiPresence::Incidental => {
                                    gn_script::UiPresence::Incidental
                                }
                                gn_scene::UiPresence::Diegetic => gn_script::UiPresence::Diegetic,
                            },
                            layer: ui.layer,
                            visible: self
                                .scripts
                                .ui_visuals()
                                .iter()
                                .find_map(|(id, visual)| {
                                    if self.entity_by_id(*id) == Some(entity) {
                                        Some(visual.visible)
                                    } else {
                                        None
                                    }
                                })
                                .unwrap_or(true),
                            enabled: self
                                .scripts
                                .ui_visuals()
                                .iter()
                                .find_map(|(id, visual)| {
                                    if self.entity_by_id(*id) == Some(entity) {
                                        Some(visual.enabled)
                                    } else {
                                        None
                                    }
                                })
                                .unwrap_or(true),
                            focused: self.focused_ui == Some(entity),
                            tab_stop: ui.tab_stop,
                            tab_index: ui.tab_index,
                            clip_children: ui.clip_children,
                            anchor: gn_script::UiAnchor {
                                x: ui.anchor.0.x,
                                y: ui.anchor.0.y,
                            },
                            dock: match ui.dock {
                                gn_scene::UiDock::None => gn_script::UiDock::None,
                                gn_scene::UiDock::Top => gn_script::UiDock::Top,
                                gn_scene::UiDock::Bottom => gn_script::UiDock::Bottom,
                                gn_scene::UiDock::Left => gn_script::UiDock::Left,
                                gn_scene::UiDock::Right => gn_script::UiDock::Right,
                                gn_scene::UiDock::Fill => gn_script::UiDock::Fill,
                            },
                        }),
                        transform2d: self.world.transform2d_of(entity).map(|transform| {
                            gn_script::Transform2DState {
                                position: transform.position.to_array(),
                                position_z: transform.position_z,
                                size: transform.size.to_array(),
                                rotation: transform.rotation,
                                rotation_3d: transform.rotation_3d,
                                plane: match transform.plane {
                                    gn_scene::UiPlane::Xy => gn_script::UiPlane::Xy,
                                    gn_scene::UiPlane::Xz => gn_script::UiPlane::Xz,
                                    gn_scene::UiPlane::Zy => gn_script::UiPlane::Zy,
                                },
                            }
                        }),
                        texture: None,
                    }
                })
                .collect(),
        }
    }

    /// Logs, errores y órdenes de una tanda de informes de script.
    fn handle_reports(&mut self, reports: Vec<gn_script::CallReport>) {
        let mut commands = Vec::new();
        for report in reports {
            for log in report.logs {
                match log.level {
                    gn_script::LogLevel::Info => info!("[script] {}", log.message),
                    gn_script::LogLevel::Warn => warn!("[script] {}", log.message),
                    gn_script::LogLevel::Error => {
                        gn_log::error!("[script] {}", log.message)
                    }
                }
            }
            if let Some(error) = report.error {
                gn_log::error!("script: {error}");
                self.last_script_error = Some(error);
            }
            commands.extend(report.commands);
        }
        self.apply_commands(commands);
    }

    /// Aplica las órdenes de los scripts al mundo, la física y el audio.
    /// Los refrescos de collider/cuerpo se difieren al final para ver la
    /// escala y la pose ya aplicadas en este mismo paso.
    fn apply_commands(&mut self, commands: Vec<gn_script::HostCommand>) {
        let mut colliders_to_refresh: std::collections::HashSet<gn_scene::Entity> =
            std::collections::HashSet::new();
        let mut bodies_to_refresh: std::collections::HashSet<gn_scene::Entity> =
            std::collections::HashSet::new();
        let mut poses_to_sync: std::collections::HashSet<gn_scene::Entity> =
            std::collections::HashSet::new();
        for command in commands {
            match command {
                gn_script::HostCommand::Quit => self.running = false,
                gn_script::HostCommand::SetName { entity, name } => {
                    if let Some(target) = self.entity_by_id(entity) {
                        let _ = self.world.insert(target, gn_scene::Name(name));
                    }
                }
                gn_script::HostCommand::SetPosition { entity, position }
                | gn_script::HostCommand::SetWorldPosition { entity, position } => {
                    if let Some(target) = self.entity_by_id(entity) {
                        set_global_position(&mut self.world, target, Vec3::from_array(position));
                        poses_to_sync.insert(target);
                    }
                }
                gn_script::HostCommand::SetRotation { entity, rotation }
                | gn_script::HostCommand::SetWorldRotation { entity, rotation } => {
                    if let Some(target) = self.entity_by_id(entity) {
                        set_global_rotation(&mut self.world, target, quat_from_degrees(rotation));
                        poses_to_sync.insert(target);
                    }
                }
                gn_script::HostCommand::SetScale { entity, scale } => {
                    if let Some(target) = self.entity_by_id(entity)
                        && let Some(mut transform) = self.world.transform_of(target)
                    {
                        transform.scale = Vec3::from_array(scale);
                        let _ = self.world.insert(target, transform);
                    }
                }
                gn_script::HostCommand::Translate { entity, delta } => {
                    if let Some(target) = self.entity_by_id(entity)
                        && let Some(global) = self.world.global_transform_of(target)
                    {
                        let position =
                            global.transform_point3(Vec3::ZERO) + Vec3::from_array(delta);
                        set_global_position(&mut self.world, target, position);
                        poses_to_sync.insert(target);
                    }
                }
                gn_script::HostCommand::Rotate { entity, delta } => {
                    if let Some(target) = self.entity_by_id(entity)
                        && let Some(global) = self.world.global_transform_of(target)
                    {
                        let (_, rotation, _) = global.to_scale_rotation_translation();
                        set_global_rotation(
                            &mut self.world,
                            target,
                            rotation * quat_from_degrees(delta),
                        );
                        poses_to_sync.insert(target);
                    }
                }
                gn_script::HostCommand::SetVelocity { entity, velocity } => {
                    if let Some(target) = self.entity_by_id(entity)
                        && let Some(physics) = &mut self.physics
                    {
                        physics.set_body_velocity(target, Vec3::from_array(velocity));
                    }
                }
                gn_script::HostCommand::ApplyImpulse { entity, impulse } => {
                    if let Some(target) = self.entity_by_id(entity)
                        && let Some(physics) = &mut self.physics
                    {
                        physics.apply_impulse(target, Vec3::from_array(impulse));
                    }
                }
                gn_script::HostCommand::ApplyForce { entity, force } => {
                    if let Some(target) = self.entity_by_id(entity)
                        && let Some(physics) = &mut self.physics
                    {
                        physics.apply_force(target, Vec3::from_array(force));
                    }
                }
                gn_script::HostCommand::SetColliderOffset { entity, offset } => {
                    if let Some(target) = self.entity_by_id(entity)
                        && let Some(mut collider) = self.world.collider_of(target)
                    {
                        collider.offset = Vec3::from_array(offset);
                        let _ = self.world.insert(target, collider);
                        colliders_to_refresh.insert(target);
                    }
                }
                gn_script::HostCommand::SetColliderScale { entity, scale } => {
                    if let Some(target) = self.entity_by_id(entity)
                        && let Some(mut collider) = self.world.collider_of(target)
                    {
                        collider.scale = Vec3::from_array(scale);
                        let _ = self.world.insert(target, collider);
                        colliders_to_refresh.insert(target);
                    }
                }
                gn_script::HostCommand::SetColliderTrigger { entity, is_trigger } => {
                    if let Some(target) = self.entity_by_id(entity)
                        && let Some(mut collider) = self.world.collider_of(target)
                    {
                        collider.is_trigger = is_trigger;
                        let _ = self.world.insert(target, collider);
                        colliders_to_refresh.insert(target);
                    }
                }
                gn_script::HostCommand::SetLightColor { entity, color } => {
                    if let Some(target) = self.entity_by_id(entity)
                        && let Some(mut light) = self.world.light_of(target)
                    {
                        light.color = color;
                        let _ = self.world.insert(target, light);
                    }
                }
                gn_script::HostCommand::SetLightIntensity { entity, intensity } => {
                    if let Some(target) = self.entity_by_id(entity)
                        && let Some(mut light) = self.world.light_of(target)
                    {
                        light.intensity = intensity;
                        let _ = self.world.insert(target, light);
                    }
                }
                gn_script::HostCommand::SetLightRange { entity, range } => {
                    if let Some(target) = self.entity_by_id(entity)
                        && let Some(mut light) = self.world.light_of(target)
                    {
                        light.range = range;
                        let _ = self.world.insert(target, light);
                    }
                }
                gn_script::HostCommand::SetPhysicsGravity {
                    entity,
                    use_gravity,
                } => {
                    if let Some(target) = self.entity_by_id(entity)
                        && let Some(mut body) = self.world.physics_of(target)
                    {
                        body.use_gravity = use_gravity;
                        let _ = self.world.insert(target, body);
                        bodies_to_refresh.insert(target);
                    }
                }
                gn_script::HostCommand::SetPhysicsMass { entity, mass } => {
                    if let Some(target) = self.entity_by_id(entity)
                        && let Some(mut body) = self.world.physics_of(target)
                    {
                        body.mass = mass;
                        let _ = self.world.insert(target, body);
                        bodies_to_refresh.insert(target);
                    }
                }
                gn_script::HostCommand::SetPhysicsPushable { entity, pushable } => {
                    if let Some(target) = self.entity_by_id(entity)
                        && let Some(mut body) = self.world.physics_of(target)
                    {
                        body.pushable = pushable;
                        let _ = self.world.insert(target, body);
                        bodies_to_refresh.insert(target);
                    }
                }
                gn_script::HostCommand::AudioPlay {
                    handle,
                    path,
                    volume,
                    looping,
                } => {
                    let absolute = self.asset_root.join(&path);
                    let played = if looping {
                        self.audio.play_loop(&absolute, volume)
                    } else {
                        self.audio.play(&absolute, volume)
                    };
                    if let Some(engine) = played {
                        self.audio_handles.insert(handle, engine);
                    }
                }
                gn_script::HostCommand::AudioPlayAt {
                    handle,
                    path,
                    position,
                    volume,
                    max_dist,
                    looping: _,
                } => {
                    let absolute = self.asset_root.join(&path);
                    let options = gn_audio::SoundOptions::new(
                        volume,
                        max_dist.unwrap_or(gn_audio::DEFAULT_MAX_DISTANCE),
                    );
                    if let Some(engine) =
                        self.audio
                            .play_at(&absolute, Vec3::from_array(position), options)
                    {
                        self.audio_handles.insert(handle, engine);
                    }
                }
                gn_script::HostCommand::AudioPlayOn {
                    handle,
                    path,
                    entity,
                    volume,
                    max_dist,
                    looping,
                } => {
                    let absolute = self.asset_root.join(&path);
                    let options = gn_audio::SoundOptions::new(
                        volume,
                        max_dist.unwrap_or(gn_audio::DEFAULT_MAX_DISTANCE),
                    );
                    let position = self.entity_position(entity).unwrap_or_default();
                    let played = if looping {
                        self.audio.loop_on(&absolute, entity, position, options)
                    } else {
                        self.audio.play_on(&absolute, entity, position, options)
                    };
                    if let Some(engine) = played {
                        self.audio_handles.insert(handle, engine);
                    }
                }
                gn_script::HostCommand::AudioStop { handle } => {
                    if let Some(engine) = self.audio_handles.remove(&handle) {
                        self.audio.stop(engine);
                    }
                }
                gn_script::HostCommand::AudioPause { handle } => {
                    if let Some(engine) = self.audio_handles.get(&handle) {
                        self.audio.pause(*engine);
                    }
                }
                gn_script::HostCommand::AudioResume { handle } => {
                    if let Some(engine) = self.audio_handles.get(&handle) {
                        self.audio.resume(*engine);
                    }
                }
                gn_script::HostCommand::AudioSetVolume { handle, volume } => {
                    if let Some(engine) = self.audio_handles.get(&handle) {
                        self.audio.set_volume(*engine, volume);
                    }
                }
                gn_script::HostCommand::AudioStopAll => {
                    self.audio.stop_all();
                    self.audio_handles.clear();
                }
                gn_script::HostCommand::SetUiLayer { entity, layer } => {
                    if let Some(entity) = self.entity_by_id(entity) {
                        let current = self.world.ui_of(entity).unwrap_or_default();
                        if let Err(err) = self.world.insert(
                            entity,
                            gn_scene::Ui {
                                layer: layer.max(gn_scene::Ui::MIN_LAYER),
                                ..current
                            },
                        ) {
                            warn!("runtime: no se pudo aplicar Ui.layer: {err}");
                        }
                    }
                }
                gn_script::HostCommand::SetUiPresence { entity, presence } => {
                    if let Some(entity) = self.entity_by_id(entity) {
                        let current = self.world.ui_of(entity).unwrap_or_default();
                        let presence = match presence {
                            gn_script::UiPresence::Incidental => gn_scene::UiPresence::Incidental,
                            gn_script::UiPresence::Diegetic => gn_scene::UiPresence::Diegetic,
                        };
                        if let Err(err) = self.world.insert(
                            entity,
                            gn_scene::Ui {
                                presence,
                                ..current
                            },
                        ) {
                            warn!("runtime: no se pudo aplicar Ui.presence: {err}");
                        }
                    }
                }
                gn_script::HostCommand::SetTransform2D { entity, transform } => {
                    if let Some(entity) = self.entity_by_id(entity) {
                        let plane = self
                            .world
                            .transform2d_of(entity)
                            .map(|transform| transform.plane)
                            .unwrap_or(gn_scene::UiPlane::Xy);
                        if let Err(err) = self.world.insert(
                            entity,
                            gn_scene::Transform2D {
                                position: gn_math::Vec2::from(transform.position),
                                position_z: transform.position_z,
                                size: gn_math::Vec2::from(transform.size),
                                rotation: transform.rotation,
                                rotation_3d: transform.rotation_3d,
                                plane,
                            },
                        ) {
                            warn!("runtime: no se pudo aplicar Transform2D: {err}");
                        }
                    }
                }
                gn_script::HostCommand::SetTransform2DPlane { entity, plane } => {
                    if let Some(entity) = self.entity_by_id(entity) {
                        let current = self.world.transform2d_of(entity);
                        let plane = match plane {
                            gn_script::UiPlane::Xy => gn_scene::UiPlane::Xy,
                            gn_script::UiPlane::Xz => gn_scene::UiPlane::Xz,
                            gn_script::UiPlane::Zy => gn_scene::UiPlane::Zy,
                        };
                        if let Some(current) = current {
                            if let Err(err) = self.world.insert(
                                entity,
                                gn_scene::Transform2D {
                                    position: current.position,
                                    position_z: current.position_z,
                                    size: current.size,
                                    rotation: current.rotation,
                                    rotation_3d: current.rotation_3d,
                                    plane,
                                },
                            ) {
                                warn!("runtime: no se pudo aplicar Transform2D.plane: {err}");
                            }
                        }
                    }
                }
                gn_script::HostCommand::SetTextureMapping {
                    entity,
                    wrap_mode,
                    uv_tiling,
                    uv_offset,
                    uv_rotation,
                } => {
                    if let Some(entity) = self.entity_by_id(entity) {
                        let wrap = match wrap_mode.as_str() {
                            "clamp" => gn_scene::TextureWrapMode::Clamp,
                            _ => gn_scene::TextureWrapMode::Repeat,
                        };
                        let _ = self.world.insert(
                            entity,
                            gn_scene::TextureMapping {
                                wrap_mode: wrap,
                                uv_tiling,
                                uv_offset,
                                uv_rotation,
                            },
                        );
                    }
                }
                gn_script::HostCommand::SetUiAnchor { entity, anchor } => {
                    if let Some(target) = self.entity_by_id(entity) {
                        let current = self.world.ui_of(target).unwrap_or_default();
                        if let Err(err) = self.world.insert(
                            target,
                            gn_scene::Ui {
                                anchor: gn_scene::UiAnchor(gn_math::Vec2::new(anchor.x, anchor.y)),
                                ..current
                            },
                        ) {
                            warn!("runtime: no se pudo aplicar Ui.anchor: {err}");
                        }
                    }
                }
                gn_script::HostCommand::SetUiDock { entity, dock } => {
                    if let Some(target) = self.entity_by_id(entity) {
                        let current = self.world.ui_of(target).unwrap_or_default();
                        let dock = match dock {
                            gn_script::UiDock::None => gn_scene::UiDock::None,
                            gn_script::UiDock::Top => gn_scene::UiDock::Top,
                            gn_script::UiDock::Bottom => gn_scene::UiDock::Bottom,
                            gn_script::UiDock::Left => gn_scene::UiDock::Left,
                            gn_script::UiDock::Right => gn_scene::UiDock::Right,
                            gn_script::UiDock::Fill => gn_scene::UiDock::Fill,
                        };
                        if let Err(err) =
                            self.world.insert(target, gn_scene::Ui { dock, ..current })
                        {
                            warn!("runtime: no se pudo aplicar Ui.dock: {err}");
                        }
                    }
                }
                gn_script::HostCommand::SetUiTabStop { entity, tab_stop } => {
                    if let Some(target) = self.entity_by_id(entity) {
                        let current = self.world.ui_of(target).unwrap_or_default();
                        if let Err(err) = self.world.insert(
                            target,
                            gn_scene::Ui {
                                tab_stop,
                                ..current
                            },
                        ) {
                            warn!("runtime: no se pudo aplicar Ui.tab_stop: {err}");
                        }
                    }
                }
                gn_script::HostCommand::SetUiTabIndex { entity, tab_index } => {
                    if let Some(target) = self.entity_by_id(entity) {
                        let current = self.world.ui_of(target).unwrap_or_default();
                        if let Err(err) = self.world.insert(
                            target,
                            gn_scene::Ui {
                                tab_index,
                                ..current
                            },
                        ) {
                            warn!("runtime: no se pudo aplicar Ui.tab_index: {err}");
                        }
                    }
                }
                gn_script::HostCommand::SetUiClipChildren {
                    entity,
                    clip_children,
                } => {
                    if let Some(target) = self.entity_by_id(entity) {
                        let current = self.world.ui_of(target).unwrap_or_default();
                        if let Err(err) = self.world.insert(
                            target,
                            gn_scene::Ui {
                                clip_children,
                                ..current
                            },
                        ) {
                            warn!("runtime: no se pudo aplicar Ui.clip_children: {err}");
                        }
                    }
                }
                gn_script::HostCommand::SetCursorLocked { locked } => {
                    // Apply via platform window not available here; store desired state.
                    self.cursor_locked = locked;
                    self.cursor_visible = !locked;
                }
                gn_script::HostCommand::SetCursorVisible { visible } => {
                    self.cursor_visible = visible;
                }
                gn_script::HostCommand::SetUiFocus { entity, focused } => {
                    if let Some(target) = self.entity_by_id(entity) {
                        self.apply_focus_command(target, focused);
                    }
                }
            }
        }
        self.world.propagate();
        for entity in poses_to_sync {
            for target in self.subtree(entity) {
                self.sync_body_pose(target);
            }
        }
        for entity in colliders_to_refresh {
            if let Some(physics) = &mut self.physics {
                physics.refresh_collider(&self.world, entity, &self.collision_meshes);
            }
        }
        for entity in bodies_to_refresh {
            if let Some(physics) = &mut self.physics {
                physics.refresh_body(&self.world, entity);
            }
        }
    }

    /// La entidad y sus descendientes (al mover un padre cambian sus globales).
    fn subtree(&self, entity: gn_scene::Entity) -> Vec<gn_scene::Entity> {
        let mut subtree = vec![entity];
        let mut index = 0;
        while index < subtree.len() {
            for child in self.world.children(subtree[index]) {
                subtree.push(child);
            }
            index += 1;
        }
        subtree
    }

    /// Handle vivo del índice con el que los scripts identifican la entidad.
    fn entity_by_id(&self, id: u64) -> Option<gn_scene::Entity> {
        self.world
            .entities()
            .into_iter()
            .find(|entity| u64::from(entity.index()) == id)
    }

    /// Posición global de una entidad por el id de los scripts.
    fn entity_position(&self, id: u64) -> Option<Vec3> {
        let entity = self.entity_by_id(id)?;
        let global = self.world.global_transform_of(entity)?;
        Some(global.to_scale_rotation_translation().2)
    }

    /// Lleva la pose del Transform (ya propagada) al cuerpo de Rapier.
    fn sync_body_pose(&mut self, entity: gn_scene::Entity) {
        let Some(global) = self.world.global_transform_of(entity) else {
            return;
        };
        let (_, rotation, translation) = global.to_scale_rotation_translation();
        if let Some(physics) = &mut self.physics {
            physics.set_body_pose(entity, translation, rotation);
        }
    }

    /// Reparte las entradas de contacto/disparador a los scripts de las dos
    /// entidades implicadas.
    fn dispatch_collision_events(&mut self, events: Vec<gn_physics::CollisionEvent>) {
        for event in events {
            let name_a = self.world.name_of(event.a).unwrap_or_default();
            let name_b = self.world.name_of(event.b).unwrap_or_default();
            let event_for = |other: String| match event.kind {
                gn_physics::CollisionKind::Contact => gn_script::ScriptEvent::Collision { other },
                gn_physics::CollisionKind::Trigger => gn_script::ScriptEvent::Trigger { other },
            };
            let context = self.context(gn_physics::FIXED_STEP);
            let reports =
                self.scripts
                    .event(u64::from(event.a.index()), &event_for(name_b), &context);
            self.handle_reports(reports);
            let context = self.context(gn_physics::FIXED_STEP);
            let reports =
                self.scripts
                    .event(u64::from(event.b.index()), &event_for(name_a), &context);
            self.handle_reports(reports);
        }
    }

    /// Reparte las salidas de contacto o de disparador.
    fn dispatch_collision_exits(&mut self, events: Vec<gn_physics::CollisionEvent>, trigger: bool) {
        for event in events {
            let name_a = self.world.name_of(event.a).unwrap_or_default();
            let name_b = self.world.name_of(event.b).unwrap_or_default();
            let event_for = |other: String| {
                if trigger {
                    gn_script::ScriptEvent::TriggerExit { other }
                } else {
                    gn_script::ScriptEvent::CollisionExit { other }
                }
            };
            let context = self.context(gn_physics::FIXED_STEP);
            let reports =
                self.scripts
                    .event(u64::from(event.a.index()), &event_for(name_b), &context);
            self.handle_reports(reports);
            let context = self.context(gn_physics::FIXED_STEP);
            let reports =
                self.scripts
                    .event(u64::from(event.b.index()), &event_for(name_a), &context);
            self.handle_reports(reports);
        }
    }
}

/// Pone la posición GLOBAL de `entity` reescribiendo su traslación local.
fn set_global_position(world: &mut gn_scene::World, entity: gn_scene::Entity, target: Vec3) {
    let parent_global = match world.parent_of(entity) {
        Some(parent) => world
            .global_transform_of(parent)
            .unwrap_or(gn_math::Mat4::IDENTITY),
        None => gn_math::Mat4::IDENTITY,
    };
    let local = parent_global.inverse().transform_point3(target);
    if let Some(mut transform) = world.transform_of(entity) {
        transform.translation = local;
        let _ = world.insert(entity, transform);
    }
}

/// Pone la rotación GLOBAL de `entity` reescribiendo su rotación local.
fn set_global_rotation(world: &mut gn_scene::World, entity: gn_scene::Entity, target: Quat) {
    let parent_rotation = match world.parent_of(entity) {
        Some(parent) => world
            .global_transform_of(parent)
            .map(|global| global.to_scale_rotation_translation().1)
            .unwrap_or(Quat::IDENTITY),
        None => Quat::IDENTITY,
    };
    let local = (parent_rotation.inverse() * target.normalize()).normalize();
    if let Some(mut transform) = world.transform_of(entity) {
        transform.rotation = local;
        let _ = world.insert(entity, transform);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gn_math::Vec2;

    fn temp_project(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gng_runtime_{}_{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("scenes")).unwrap();
        std::fs::create_dir_all(dir.join("assets/scripts")).unwrap();
        std::fs::write(
            dir.join("game.zenproj"),
            ProjectManifest::new("Demo").to_json().unwrap(),
        )
        .unwrap();
        let world = gn_scene::World::new();
        let json = world.to_scene(None).to_json().unwrap();
        std::fs::write(dir.join("scenes/inicio.zen"), json).unwrap();
        dir
    }

    #[test]
    fn a_project_is_found_and_validated_headless() {
        let dir = temp_project("valida");
        let project = load_project(&dir).expect("carga");
        assert_eq!(project.manifest.name, "Demo");
        assert!(project.scene.ends_with("scenes/inicio.zen"));
        let validation = validate(&project).expect("válido");
        assert_eq!(validation.name, "Demo");
        assert_eq!(validation.entities, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_script_can_quit_the_game() {
        let dir = temp_project("quit");
        let mut world = gn_scene::World::new();
        let entity = world.spawn();
        world
            .insert(
                entity,
                gn_scene::Scripts(vec![gn_scene::ScriptEntry {
                    path: "assets/scripts/salir.lua".into(),
                    vars: Default::default(),
                }]),
            )
            .unwrap();
        std::fs::write(
            dir.join("assets/scripts/salir.lua"),
            "function update(dt) game.quit() end",
        )
        .unwrap();
        world.propagate();
        let mut session = GameSession::with_collision_meshes(
            dir.clone(),
            AssetSource::from_project_root(&dir),
            world,
            std::collections::HashMap::new(),
        );
        session.start();
        session.update(1.0 / 60.0);
        assert!(!session.running, "game.quit cierra la sesión del runtime");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// D128: la UI incidental recibe el click en el runtime y su script
    /// actualiza sus propiedades visuales.
    #[test]
    fn incidental_ui_receives_mouse_events_in_the_runtime() {
        let dir = temp_project("ui_click");
        let mut world = gn_scene::World::new();
        let ui = world.spawn_empty();
        world.insert(ui, gn_scene::Ui::default()).unwrap();
        world
            .insert(
                ui,
                gn_scene::Transform2D {
                    size: gn_math::Vec2::new(100.0, 40.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(
                ui,
                gn_scene::Scripts(vec![gn_scene::ScriptEntry {
                    path: "assets/scripts/ui.lua".into(),
                    vars: Default::default(),
                }]),
            )
            .unwrap();
        std::fs::write(
            dir.join("assets/scripts/ui.lua"),
            "function on_click() text = 'clic' end",
        )
        .unwrap();
        world.propagate();
        let mut session = GameSession::with_collision_meshes(
            dir.clone(),
            AssetSource::from_project_root(&dir),
            world,
            std::collections::HashMap::new(),
        );
        session.start();
        session.set_input(gn_script::InputSnapshot {
            cursor: Some([10.0, 10.0]),
            left_down: true,
            left_pressed: true,
            ..Default::default()
        });
        session.update(1.0 / 60.0);
        session.set_input(gn_script::InputSnapshot {
            cursor: Some([10.0, 10.0]),
            left_released: true,
            ..Default::default()
        });
        session.update(1.0 / 60.0);
        let visuals = session.scripts.ui_visuals();
        assert_eq!(
            visuals[0].1.text, "clic",
            "el click llega al script de la UI"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// D134: en el runtime `clip_children` del padre llega a `UiHitRect` y a
    /// `UiItem`; el hit-test ignora la parte del hijo fuera del recorte.
    #[test]
    fn ui_clip_children_propagates_to_hit_rects_and_render_items() {
        let dir = temp_project("ui_clip");
        let mut world = gn_scene::World::new();
        let panel = world.spawn_empty();
        world
            .insert(
                panel,
                gn_scene::Ui {
                    clip_children: true,
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(
                panel,
                gn_scene::Transform2D {
                    position: Vec2::new(100.0, 100.0),
                    size: Vec2::new(50.0, 50.0),
                    ..Default::default()
                },
            )
            .unwrap();
        let child = world.spawn_empty();
        world.insert(child, gn_scene::Ui::default()).unwrap();
        world
            .insert(
                child,
                gn_scene::Transform2D {
                    position: Vec2::ZERO,
                    size: Vec2::new(200.0, 100.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world.set_parent(child, panel).unwrap();
        world.propagate();
        let session = GameSession::with_collision_meshes(
            dir.clone(),
            AssetSource::from_project_root(&dir),
            world,
            std::collections::HashMap::new(),
        );

        let rects = session.ui_hit_rects();
        let child_rect = rects
            .iter()
            .find(|hit| hit.size == Vec2::new(200.0, 100.0))
            .expect("hijo en UiHitRect");
        assert_eq!(
            child_rect.clip_rect,
            Some((Vec2::new(100.0, 100.0), Vec2::new(150.0, 150.0)))
        );
        assert_eq!(
            gn_scene::hit_test_ui(&rects, Vec2::new(120.0, 120.0)),
            Some(child_rect.entity),
            "dentro del recorte el hijo recibe el puntero"
        );
        assert_eq!(
            gn_scene::hit_test_ui(&rects, Vec2::new(220.0, 180.0)),
            None,
            "fuera del recorte del padre el hijo no recibe el puntero"
        );

        let items = session.ui_render_items();
        let child_item = items
            .iter()
            .find(|item| item.size == [200.0, 100.0])
            .expect("hijo en los items de render");
        assert_eq!(
            child_item.clip_rect,
            Some([100.0, 100.0, 150.0, 150.0]),
            "el clip viaja al vértice 2D"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// D137: la UI diegética 3D recibe el click en el runtime: el rayo desde
    /// la cámara activa la captura y dispara on_click() en su script.
    #[test]
    fn diegetic_ui_receives_click_in_the_runtime() {
        let dir = temp_project("diegetic_click");
        let mut world = gn_scene::World::new();
        // Cámara activa mirando -Z desde el origen.
        let camera = world.spawn();
        world
            .insert(
                camera,
                gn_scene::Transform {
                    translation: gn_math::Vec3::ZERO,
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(
                camera,
                gn_scene::CameraComponent {
                    is_main: true,
                    ..Default::default()
                },
            )
            .unwrap();
        // Panel diegético en el plano XY a z=-5, hijo de una entidad 3D
        // (el anclaje 3D viene del padre, D127) y cubriendo toda la pantalla
        // para que cualquier puntero lo capture.
        let anchor = world.spawn();
        world
            .insert(
                anchor,
                gn_scene::Transform {
                    translation: gn_math::Vec3::new(0.0, 0.0, -5.0),
                    ..Default::default()
                },
            )
            .unwrap();
        let ui = world.spawn_empty();
        world
            .insert(
                ui,
                gn_scene::Ui {
                    presence: gn_scene::UiPresence::Diegetic,
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(
                ui,
                gn_scene::Transform2D {
                    position: gn_math::Vec2::new(-100.0, -100.0),
                    position_z: 0.0,
                    size: gn_math::Vec2::new(200.0, 200.0),
                    plane: gn_scene::UiPlane::Xy,
                    rotation: 0.0,
                    rotation_3d: [0.0; 3],
                },
            )
            .unwrap();
        world.set_parent(ui, anchor).unwrap();
        world
            .insert(
                ui,
                gn_scene::Scripts(vec![gn_scene::ScriptEntry {
                    path: "assets/scripts/diegetic.lua".into(),
                    vars: Default::default(),
                }]),
            )
            .unwrap();
        std::fs::write(
            dir.join("assets/scripts/diegetic.lua"),
            "function on_click() text = 'clic' end",
        )
        .unwrap();
        world.set_ui_viewport(4.0, 4.0);
        world.propagate();
        let mut session = GameSession::with_collision_meshes(
            dir.clone(),
            AssetSource::from_project_root(&dir),
            world,
            std::collections::HashMap::new(),
        );
        session.start();
        // Pulsa y suelta con el puntero sobre el panel (la incidental no lo
        // captura: el rayo diegético sí, por el centro de la cámara).
        session.set_input(gn_script::InputSnapshot {
            cursor: Some([2.0, 2.0]),
            left_down: true,
            left_pressed: true,
            ..Default::default()
        });
        session.update(1.0 / 60.0);
        session.set_input(gn_script::InputSnapshot {
            cursor: Some([2.0, 2.0]),
            left_released: true,
            ..Default::default()
        });
        session.update(1.0 / 60.0);
        let visuals = session.scripts.ui_visuals();
        assert_eq!(
            visuals[0].1.text, "clic",
            "el click diegético llega al script (D137)"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// D137: `input.set_cursor_locked(true)` se aplica al GameSession y el
    /// delta de ratón llega acumulado en su snapshot.
    #[test]
    fn set_cursor_locked_applies_and_carries_mouse_delta() {
        let dir = temp_project("cursor_lock");
        let mut world = gn_scene::World::new();
        let entity = world.spawn_empty();
        world
            .insert(
                entity,
                gn_scene::Scripts(vec![gn_scene::ScriptEntry {
                    path: "assets/scripts/cursor.lua".into(),
                    vars: Default::default(),
                }]),
            )
            .unwrap();
        std::fs::write(
            dir.join("assets/scripts/cursor.lua"),
            "function update(dt) input.set_cursor_locked(true) end",
        )
        .unwrap();
        world.propagate();
        let mut session = GameSession::with_collision_meshes(
            dir.clone(),
            AssetSource::from_project_root(&dir),
            world,
            std::collections::HashMap::new(),
        );
        session.start();
        session.set_input(gn_script::InputSnapshot {
            mouse_delta: [12.0, -4.0],
            ..Default::default()
        });
        session.update(1.0 / 60.0);
        assert!(session.cursor_locked, "set_cursor_locked(true) se aplica");
        assert_eq!(
            session.input.mouse_delta,
            [12.0, -4.0],
            "el delta de ratón llega acumulado al snapshot (D137)"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// D137: el título de ventana usa el nombre de la escena del `.zen` (o
    /// el nombre del archivo sin extensión), no el nombre interno del
    /// proyecto.
    #[test]
    fn window_title_uses_scene_name_not_project_name() {
        let con_nombre = r#"{"version":1,"name":"Nivel 1","entities":[]}"#;
        assert_eq!(
            scene_title_from(con_nombre, std::path::Path::new("scenes/nivel.zen")),
            "Nivel 1",
            "título desde el nombre de la escena"
        );
        let sin_nombre = r#"{"version":1,"entities":[]}"#;
        assert_eq!(
            scene_title_from(sin_nombre, std::path::Path::new("scenes/mapa.zen")),
            "mapa",
            "sin nombre en el .zen usa el nombre del archivo sin extensión"
        );
        // Un título de escena nunca coincide con el nombre interno del
        // proyecto (.zenproj) cuando difieren.
        assert_ne!(
            scene_title_from(con_nombre, std::path::Path::new("scenes/nivel.zen")),
            "ProyectoInterno"
        );
    }

    /// Una escena con textura, modelo de varias primitivas y Collider de
    /// forma Malla se resuelve headless (--validate) sin errores.
    #[test]
    fn a_scene_with_texture_multiprimitive_model_and_mesh_collider_validates() {
        let dir = temp_project("completo");
        std::fs::create_dir_all(dir.join("assets/models")).unwrap();
        std::fs::create_dir_all(dir.join("assets/textures")).unwrap();
        // Modelo glTF con DOS primitivas y buffer externo.
        let mut bin: Vec<u8> = Vec::new();
        for value in [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0] {
            bin.extend_from_slice(&value.to_le_bytes());
        }
        for index in [0u16, 1, 2] {
            bin.extend_from_slice(&index.to_le_bytes());
        }
        std::fs::write(dir.join("assets/models/model.bin"), &bin).unwrap();
        let gltf = r#"{
            "asset": {"version": "2.0"},
            "buffers": [{"uri": "model.bin", "byteLength": __LEN__}],
            "bufferViews": [
                {"buffer": 0, "byteOffset": 0, "byteLength": 36, "target": 34962},
                {"buffer": 0, "byteOffset": 36, "byteLength": 6, "target": 34963}
            ],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0,0,0], "max": [1,1,0]},
                {"bufferView": 1, "componentType": 5123, "count": 3, "type": "SCALAR"}
            ],
            "meshes": [{"primitives": [
                {"attributes": {"POSITION": 0}, "indices": 1},
                {"attributes": {"POSITION": 0}, "indices": 1}
            ]}],
            "nodes": [{"mesh": 0}],
            "scenes": [{"nodes": [0]}],
            "scene": 0
        }"#
        .replace("__LEN__", &bin.len().to_string());
        std::fs::write(dir.join("assets/models/model.gltf"), gltf).unwrap();
        // Textura real: un golden PNG válido del repo (crate vecino).
        let png =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../gn-app/tests/golden/cube_900x600.png");
        std::fs::copy(png, dir.join("assets/textures/tex.png")).unwrap();
        // Escena con la entidad completa.
        let mut world = gn_scene::World::new();
        let entity = world.spawn();
        world
            .insert(entity, gn_scene::Transform::default())
            .unwrap();
        world
            .insert(
                entity,
                gn_scene::MeshSource::Model("assets/models/model.gltf".into()),
            )
            .unwrap();
        world
            .insert(
                entity,
                gn_scene::TextureSource::Image("assets/textures/tex.png".into()),
            )
            .unwrap();
        world
            .insert(
                entity,
                gn_scene::Collider {
                    shape: gn_scene::ColliderShape::Mesh,
                    ..Default::default()
                },
            )
            .unwrap();
        world.propagate();
        let json = world.to_scene(None).to_json().unwrap();
        std::fs::write(dir.join("scenes/inicio.zen"), json).unwrap();
        let project = load_project(&dir).expect("proyecto");
        let validation = validate(&project).expect("paquete válido");
        assert_eq!(validation.meshes, 1, "malla visual resuelta");
        assert_eq!(validation.textures, 1, "textura resuelta");
        assert_eq!(validation.collision_meshes, 1, "collider de malla resuelto");
        // El modelo unió sus dos primitivas: 2 triángulos = 6 índices.
        let mut image_cache = gn_assets::ImageCache::new(2);
        let scene_text = std::fs::read_to_string(&project.scene).unwrap();
        let scene = gn_scene::SceneFile::from_json(&scene_text).unwrap();
        let world = gn_scene::World::from_scene(&scene).unwrap();
        let prepared = prepare_assets(&project.asset_source, &world, &mut image_cache).unwrap();
        let entry = prepared.values().next().expect("recursos de la entidad");
        assert_eq!(entry.mesh.as_ref().unwrap().indices.len(), 6);
        assert_eq!(entry.collision.as_ref().unwrap().indices.len(), 2);
        let texture_width = entry
            .material
            .as_ref()
            .map(|material| material.width)
            .or_else(|| entry.compressed.as_ref().map(|compressed| compressed.width))
            .expect("textura resuelta");
        assert_eq!(texture_width, 900);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Un glTF con varios nodos se resuelve en el runtime por piezas: cada
    /// `ModelPiece` sube su geometría local (sin hornear la transform) y cada
    /// `ModelImage` su imagen embebida concreta.
    #[test]
    fn prepare_assets_resolves_model_pieces_and_embedded_images() {
        const PIECES_GLTF: &str = r#"{
            "asset": { "version": "2.0" },
            "buffers": [{
                "uri": "data:application/octet-stream;base64,AAAAAAAAAAAAAAAAAACAPwAAAAAAAAAAAAAAAAAAgD8AAAAA",
                "byteLength": 36
            }],
            "bufferViews": [
                { "buffer": 0, "byteOffset": 0, "byteLength": 36, "target": 34962 }
            ],
            "accessors": [
                { "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
                  "min": [0.0, 0.0, 0.0], "max": [1.0, 1.0, 0.0] }
            ],
            "images": [
                { "uri": "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==" },
                { "uri": "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNgYPj/HwADAgH/5ncLrgAAAABJRU5ErkJggg==" }
            ],
            "textures": [{ "source": 0 }, { "source": 1 }],
            "materials": [
                { "alphaMode": "BLEND",
                  "pbrMetallicRoughness": { "baseColorFactor": [0.3, 0.3, 0.3, 0.35],
                    "baseColorTexture": { "index": 0 } } },
                { "pbrMetallicRoughness": { "baseColorFactor": [1.0, 0.4, 0.0, 1.0],
                    "baseColorTexture": { "index": 1 },
                    "metallicFactor": 0.25, "roughnessFactor": 0.6,
                    "metallicRoughnessTexture": { "index": 1 } } },
                { "pbrMetallicRoughness": { "baseColorFactor": [0.05, 0.05, 0.05, 1.0],
                    "metallicFactor": 0.0, "roughnessFactor": 0.8492759 } }
            ],
            "meshes": [
                { "primitives": [{ "attributes": { "POSITION": 0 }, "material": 0 }] },
                { "primitives": [{ "attributes": { "POSITION": 0 }, "material": 1 }] },
                { "primitives": [{ "attributes": { "POSITION": 0 }, "material": 2 }] }
            ],
            "nodes": [
                { "name": "root", "translation": [10.0, 0.0, 0.0], "children": [1, 2, 3] },
                { "name": "glass", "mesh": 0, "translation": [0.0, 1.0, 0.0], "scale": [2.0, 2.0, 2.0] },
                { "name": "body", "mesh": 1, "translation": [3.0, 0.0, 0.0] },
                { "name": "rubber", "mesh": 2, "translation": [-2.0, 0.0, 0.0] }
            ],
            "scenes": [{ "nodes": [0] }],
            "scene": 0
        }"#;
        let dir = temp_project("piezas");
        std::fs::create_dir_all(dir.join("assets/models")).unwrap();
        std::fs::write(dir.join("assets/models/car.gltf"), PIECES_GLTF).unwrap();
        let mut world = gn_scene::World::new();
        let glass = world.spawn();
        world
            .insert(
                glass,
                gn_scene::MeshSource::ModelPiece {
                    path: "assets/models/car.gltf".into(),
                    piece: 0,
                },
            )
            .unwrap();
        world
            .insert(
                glass,
                gn_scene::TextureSource::ModelImage {
                    path: "assets/models/car.gltf".into(),
                    image: 0,
                },
            )
            .unwrap();
        let body = world.spawn();
        world
            .insert(
                body,
                gn_scene::MeshSource::ModelPiece {
                    path: "assets/models/car.gltf".into(),
                    piece: 1,
                },
            )
            .unwrap();
        world
            .insert(
                body,
                gn_scene::TextureSource::ModelImage {
                    path: "assets/models/car.gltf".into(),
                    image: 1,
                },
            )
            .unwrap();
        let rubber = world.spawn();
        world
            .insert(
                rubber,
                gn_scene::MeshSource::ModelPiece {
                    path: "assets/models/car.gltf".into(),
                    piece: 2,
                },
            )
            .unwrap();
        let overridden = world.spawn();
        world
            .insert(
                overridden,
                gn_scene::MeshSource::ModelPiece {
                    path: "assets/models/car.gltf".into(),
                    piece: 1,
                },
            )
            .unwrap();
        world
            .insert(
                overridden,
                gn_scene::TextureSource::ModelImage {
                    path: "assets/models/car.gltf".into(),
                    image: 0,
                },
            )
            .unwrap();
        let project = load_project(&dir).expect("proyecto");
        let mut image_cache = gn_assets::ImageCache::new(2);
        let prepared = prepare_assets(&project.asset_source, &world, &mut image_cache).unwrap();
        assert_eq!(prepared.len(), 4);
        let glass_entry = prepared.get(&glass).expect("glass preparado");
        let glass_mesh = glass_entry.mesh.as_ref().expect("malla de glass");
        assert_eq!(
            glass_entry.mesh_key.as_deref(),
            Some("model:assets/models/car.gltf#0")
        );
        assert_eq!(
            glass_mesh.positions,
            vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            "la geometría de la pieza se conserva local: la transform vive en la entidad"
        );
        assert_eq!(glass_mesh.indices, vec![0, 1, 2]);
        assert_eq!(
            glass_entry.material_key.as_deref(),
            Some("model:assets/models/car.gltf:0")
        );
        let glass_material = glass_entry.material.as_ref().expect("imagen 0");
        assert_eq!((glass_material.width, glass_material.height), (1, 1));
        let glass_pbr = glass_entry
            .pbr_material
            .as_ref()
            .expect("material PBR de glass");
        assert_eq!(glass_pbr.material.metallic_factor, 1.0);
        assert_eq!(glass_pbr.material.roughness_factor, 1.0);
        assert_eq!(glass_pbr.material.metallic_roughness_texture, None);
        assert_eq!(glass_pbr.base_color_image, Some(0));

        let body_entry = prepared.get(&body).expect("body preparado");
        assert_eq!(
            body_entry.mesh_key.as_deref(),
            Some("model:assets/models/car.gltf#1")
        );
        assert_eq!(
            body_entry.material_key.as_deref(),
            Some("model:assets/models/car.gltf:1")
        );
        assert!(body_entry.material.is_some());
        let body_pbr = body_entry
            .pbr_material
            .as_ref()
            .expect("material PBR de body");
        assert!((body_pbr.material.metallic_factor - 0.25).abs() < 1e-6);
        assert!((body_pbr.material.roughness_factor - 0.6).abs() < 1e-6);
        assert_eq!(
            body_pbr.material.metallic_roughness_texture,
            Some(1),
            "body conserva la textura MR remapeada"
        );
        assert_eq!(body_pbr.base_color_image, Some(1));

        let rubber_entry = prepared.get(&rubber).expect("rubber preparado");
        assert_eq!(
            rubber_entry.mesh_key.as_deref(),
            Some("model:assets/models/car.gltf#2")
        );
        assert_eq!(rubber_entry.material_key, None, "rubber no tiene textura");
        assert!(rubber_entry.material.is_none());
        let rubber_pbr = rubber_entry
            .pbr_material
            .as_ref()
            .expect("material PBR de rubber");
        assert_eq!(rubber_pbr.material.metallic_factor, 0.0);
        assert!((rubber_pbr.material.roughness_factor - 0.8492759).abs() < 1e-6);
        assert_eq!(
            rubber_pbr.material.metallic_roughness_texture, None,
            "rubber no tiene textura MR: factor solo"
        );
        assert_eq!(rubber_pbr.base_color_image, None);

        let overridden_entry = prepared
            .get(&overridden)
            .expect("pieza con textura sustituida");
        assert!(
            overridden_entry.pbr_material.is_none(),
            "una textura distinta a la imagen base sustituye al material PBR"
        );
        assert_eq!(
            overridden_entry.material_key.as_deref(),
            Some("model:assets/models/car.gltf:0")
        );
        assert!(overridden_entry.material.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn prepare_assets_preserves_texture_mapping() {
        const PNG_1X1: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        let dir = temp_project("runtime_mapping");
        std::fs::create_dir_all(dir.join("assets/textures")).unwrap();
        std::fs::write(dir.join("assets/textures/tex.png"), PNG_1X1).unwrap();

        let mut world = gn_scene::World::new();
        let entity = world.spawn_empty();
        world.insert(entity, gn_scene::Name("E".into())).unwrap();
        world.insert(entity, gn_scene::MeshSource::Cube).unwrap();
        world
            .insert(
                entity,
                gn_scene::TextureSource::Image("assets/textures/tex.png".into()),
            )
            .unwrap();
        world
            .insert(
                entity,
                gn_scene::TextureMapping {
                    wrap_mode: gn_scene::TextureWrapMode::Clamp,
                    uv_tiling: [0.5, 2.0],
                    uv_offset: [0.25, 0.75],
                    uv_rotation: 45.0,
                },
            )
            .unwrap();
        world.propagate();
        let json = world.to_scene(None).to_json().unwrap();
        std::fs::write(dir.join("scenes/inicio.zen"), json).unwrap();

        let project = load_project(&dir).expect("proyecto");
        let mut image_cache = gn_assets::ImageCache::new(2);
        let scene_text = std::fs::read_to_string(&project.scene).unwrap();
        let scene = gn_scene::SceneFile::from_json(&scene_text).unwrap();
        let world = gn_scene::World::from_scene(&scene).unwrap();
        let prepared = prepare_assets(&project.asset_source, &world, &mut image_cache).unwrap();
        let entry = prepared.values().next().expect("recursos de la entidad");
        assert_eq!(
            entry.texture_mapping.wrap_mode,
            gn_scene::TextureWrapMode::Clamp
        );
        assert_eq!(entry.texture_mapping.uv_tiling, [0.5, 2.0]);
        assert_eq!(entry.texture_mapping.uv_offset, [0.25, 0.75]);
        assert_eq!(entry.texture_mapping.uv_rotation, 45.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_without_project_fails_clearly() {
        let dir = std::env::temp_dir().join(format!("gng_runtime_vacio_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let error = load_project(&dir).expect_err("sin manifiesto");
        assert!(error.contains(".zenproj"), "{error}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// D132: apply_ui_visual_transforms aplica position/size/rotation
    /// declarados en un script .lua al Transform2D de la entidad UI.
    #[test]
    fn ui_visual_transform_applies_from_lua_script() {
        let dir = temp_project("ui_transform");
        std::fs::write(
            dir.join("assets/scripts/button.lua"),
            "position = { x = 100.0, y = 200.0 }\nsize = { w = 300.0, h = 80.0 }\nrotation = 45.0\n",
        )
        .unwrap();

        let mut world = gn_scene::World::new();
        let entity = world.spawn_empty();
        world
            .insert(
                entity,
                gn_scene::Ui {
                    presence: gn_scene::UiPresence::Incidental,
                    layer: 1,
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(
                entity,
                gn_scene::Transform2D {
                    position: Vec2::ZERO,
                    position_z: 0.0,
                    size: Vec2::ZERO,
                    rotation: 0.0,
                    rotation_3d: [0.0; 3],
                    plane: gn_scene::UiPlane::Xy,
                },
            )
            .unwrap();
        world
            .insert(
                entity,
                gn_scene::Scripts(vec![gn_scene::ScriptEntry {
                    path: "assets/scripts/button.lua".into(),
                    vars: Default::default(),
                }]),
            )
            .unwrap();
        world.propagate();

        crate::apply_ui_visual_transforms(&mut world, &AssetSource::from_root(&dir));

        let transform = world.transform2d_of(entity).unwrap();
        assert_eq!(
            transform.position,
            Vec2::new(100.0, 200.0),
            "position desde el script .lua"
        );
        assert_eq!(
            transform.size,
            Vec2::new(300.0, 80.0),
            "size desde el script .lua"
        );
        assert_eq!(transform.rotation, 45.0, "rotación desde el script .lua");

        let global = world
            .global_transform2d_of(entity)
            .expect("GlobalTransform2D tras aplicar el script");
        assert_eq!(
            global.size,
            Vec2::new(300.0, 80.0),
            "el hit-test y el dibujo leen el global propagado"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// El puntero solo alimenta el hit-test dentro de la ventana y, al
    /// entrar o reentrar, no arrastra un salto desde la última posición.
    #[test]
    fn pointer_only_feeds_hit_test_inside_the_window() {
        let mut pointer = PointerState::default();
        assert_eq!(
            pointer.cursor(),
            None,
            "al arrancar el cursor no está sobre la ventana"
        );
        assert_eq!(
            pointer.moved_to((320.0, 180.0)),
            (0.0, 0.0),
            "al entrar no hay salto"
        );
        assert_eq!(pointer.cursor(), Some([320.0, 180.0]));
        assert_eq!(
            pointer.moved_to((330.0, 175.0)),
            (10.0, -5.0),
            "delta mientras está dentro"
        );
        pointer.left();
        assert_eq!(pointer.cursor(), None, "fuera de la ventana no hay hover");
        assert_eq!(
            pointer.moved_to((100.0, 100.0)),
            (0.0, 0.0),
            "al reentrar no hay salto"
        );
    }

    /// Con el cursor bloqueado por Lua, el delta crudo (píxeles físicos) se
    /// acumula en la posición y el cursor vuelve a estar dentro.
    #[test]
    fn locked_pointer_accumulates_raw_delta() {
        let mut pointer = PointerState::default();
        pointer.accumulate((12.0, -4.0));
        assert_eq!(pointer.cursor(), Some([12.0, -4.0]));
        pointer.accumulate((1.5, 2.0));
        assert_eq!(pointer.cursor(), Some([13.5, -2.0]));
    }

    /// Escribe un archivo `.zpak` mínimo en `path` con las entradas dadas.
    fn write_zpak(path: &std::path::Path, entries: &[(&str, &[u8])]) {
        use std::io::Write;
        let mut out = Vec::new();
        out.write_all(b"ZPAK").unwrap();
        out.write_all(&1u32.to_le_bytes()).unwrap();
        out.write_all(&(entries.len() as u32).to_le_bytes())
            .unwrap();
        for (rel, content) in entries {
            let p = rel.as_bytes();
            out.write_all(&(p.len() as u32).to_le_bytes()).unwrap();
            out.write_all(p).unwrap();
            out.write_all(&(content.len() as u32).to_le_bytes())
                .unwrap();
            out.write_all(content).unwrap();
        }
        std::fs::write(path, &out).unwrap();
    }

    #[test]
    fn zen_config_from_zpak_applies_window_and_scene() {
        let root = temp_project("runtime_zpak");
        std::fs::write(root.join("scenes/inicio.zen"), r#"{"name":"Inicio"}"#).unwrap();

        let config = gn_project::ZenConfig {
            game_name: "Mi Juego".into(),
            window_title: "Mi Título".into(),
            icon_path: None,
            window_mode: gn_project::WindowMode::Maximized,
            resolution: [1920, 1080],
            start_scene: Some("scenes/inicio.zen".into()),
        };
        write_zpak(
            &root.join("game.zpak"),
            &[
                (
                    "zen.config",
                    serde_json::to_string(&config).unwrap().as_bytes(),
                ),
                ("scenes/inicio.zen", r#"{"name":"Inicio"}"#.as_bytes()),
            ],
        );

        let project = load_project(&root).expect("carga");
        eprintln!(
            "DBG zpak_exists={} zen_config={:?}",
            root.join("game.zpak").is_file(),
            project.zen_config
        );
        assert_eq!(
            project.zen_config.as_ref().unwrap().window_title,
            "Mi Título"
        );
        assert_eq!(
            project.window_config().scene,
            Some("scenes/inicio.zen".into())
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn zen_config_from_folder_falls_back_to_zenproj() {
        let root = temp_project("runtime_folder");
        let project = load_project(&root).expect("carga");
        assert!(project.zen_config.is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn first_scene_discovered_from_zpak_without_disk_folder() {
        let root = std::env::temp_dir().join(format!(
            "gng_runtime_{}_first_scene_zpak",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        // Manifiesto sin bloque game (sin start_scene).
        std::fs::write(
            root.join("game.zenproj"),
            ProjectManifest::new("Demo").to_json().unwrap(),
        )
        .unwrap();
        // zen.config sin start_scene.
        let config = gn_project::ZenConfig {
            game_name: "Demo".into(),
            window_title: "Demo".into(),
            icon_path: None,
            window_mode: gn_project::WindowMode::Windowed,
            resolution: [1280, 720],
            start_scene: None,
        };
        // Escenas solo dentro del zpak, sin carpeta scenes/ en disco.
        let scene_a = r#"{"name":"Escena A"}"#;
        let scene_b = r#"{"name":"Escena B"}"#;
        // Empaquetar manualmente con el formato ZPAK del runtime.
        use std::io::Write;
        let mut out = Vec::new();
        out.write_all(b"ZPAK").unwrap();
        out.write_all(&1u32.to_le_bytes()).unwrap();
        let entries = [
            ("zen.config", serde_json::to_string(&config).unwrap()),
            ("scenes/a.zen", scene_a.to_string()),
            ("scenes/b.zen", scene_b.to_string()),
        ];
        out.write_all(&(entries.len() as u32).to_le_bytes())
            .unwrap();
        for (rel, content) in &entries {
            let p = rel.as_bytes();
            out.write_all(&(p.len() as u32).to_le_bytes()).unwrap();
            out.write_all(p).unwrap();
            out.write_all(&(content.len() as u32).to_le_bytes())
                .unwrap();
            out.write_all(content.as_bytes()).unwrap();
        }
        std::fs::write(root.join("game.zpak"), &out).unwrap();
        // Asegurarse de que no haya carpeta scenes/ en disco.
        let _ = std::fs::remove_dir_all(root.join("scenes"));

        let project = load_project(&root).expect("carga desde zpak sin start_scene");
        assert_eq!(
            project.scene.file_name().and_then(|name| name.to_str()),
            Some("a.zen")
        );
        let text = project
            .asset_source
            .read_text(project.scene.to_str().unwrap())
            .expect("escena legible");
        assert!(text.contains("Escena A"));

        let _ = std::fs::remove_dir_all(&root);
    }
}
