//! Carga de glTF en CPU (sin Vulkan). Envuelve el crate `gltf` sin exponer ninguno
//! de sus tipos en la API pública (igual que `gn-scene` con `hecs`, D44/D49).
//!
//! Convenciones (D49): glTF es mano derecha, Y arriba, UV origen arriba-izquierda
//! y front face CCW, igual que el motor. **No se voltea la V.** Solo triángulos.
//! Los archivos son entrada no confiable: no hay `unwrap`/`panic`; los errores
//! devuelven `AssetError`.

use std::{fmt, path::Path};

use gn_core::compressed_texture::{CompressedMip, CompressedTextureData, CompressedTextureFormat};
use gn_core::store::Cache;
use gn_math::{Mat4, Vec3};

/// CachÃ© de imÃ¡genes decodificadas por contenido codificado (D56).
pub type ImageCache = Cache<(Vec<u8>, bool), ImageData>;

// El descriptor compartido vive en gn-core; se usa cualificado donde haga falta.

/// Datos de una imagen RGBA8.
#[derive(Debug, Clone, PartialEq)]
pub struct ImageData {
    pub width: u32,
    pub height: u32,
    /// RGBA8, `width*height*4` bytes.
    pub pixels: Vec<u8>,
}

/// Modo de alfa de un material glTF (`alphaMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MaterialAlphaMode {
    #[default]
    Opaque,
    Mask,
    Blend,
}

/// Material base (sin PBR): factor de color + textura base opcional.
#[derive(Debug, Clone, PartialEq)]
pub struct MaterialData {
    pub base_color_factor: [f32; 4],
    pub base_color_texture: Option<usize>,
    pub metallic_factor: f32,
    pub roughness_factor: f32,
    pub metallic_roughness_texture: Option<usize>,
    pub normal_texture: Option<usize>,
    pub normal_scale: f32,
    pub occlusion_texture: Option<usize>,
    pub occlusion_strength: f32,
    pub emissive_texture: Option<usize>,
    pub emissive_factor: [f32; 3],
    pub emissive_strength: f32,
    /// Modo spec/gloss (KHR_materials_pbrSpecularGlossiness). En ese modo
    /// `metallic_factor` es 0 y `roughness_factor` es 1 - glossiness, y el
    /// shader usa `specular_factor` como F0: no hay degradación a
    /// metálico/rugosidad (D160).
    pub spec_gloss: bool,
    pub specular_factor: [f32; 3],
    pub glossiness_factor: f32,
    /// Textura specularGlossiness (RGBA: especular en RGB, glossiness en A).
    pub specular_glossiness_texture: Option<usize>,
    pub alpha_mode: MaterialAlphaMode,
    pub alpha_cutoff: f32,
    pub double_sided: bool,
}

/// Primitiva de dibujo: posiciones, normales, uv0, índices u32 y material.
#[derive(Debug, Clone, PartialEq)]
pub struct PrimitiveData {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub tangents: Vec<[f32; 4]>,
    pub indices: Vec<u32>,
    pub material: usize,
}

/// Sección de índices de una sub-malla agrupada por material (D155).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubMesh {
    pub index_offset: u32,
    pub index_count: u32,
    pub material_index: usize,
}

/// Nodo con TRS local, padre y primitivas (índices a `ModelData::primitives`).
#[derive(Debug, Clone, PartialEq)]
pub struct NodeData {
    pub name: String,
    pub parent: Option<usize>,
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
    pub primitives: Vec<usize>,
}

/// Pieza dibujable extraída de un nodo con geometría: una primitiva con su
/// nombre, su transform (local respecto al padre glTF y acumulado respecto a
/// la raíz del modelo) y su material/textura embebida.
///
/// La geometría de `ModelData::primitives` está en espacio local del nodo:
/// para dibujar la pieza en una escena se usa su transform, nunca dos veces.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelPiece {
    /// Nodo glTF de origen (índice en `ModelData::nodes`).
    pub node: usize,
    /// Primitiva que dibuja (índice en `ModelData::primitives`).
    pub primitive: usize,
    /// Nombre de la pieza: el del nodo o `<stem>_sub_<n>` si falta.
    pub name: String,
    /// TRS local del nodo respecto a su padre glTF.
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
    /// TRS acumulado desde la raíz del modelo (para colgar la pieza de la
    /// raíz de la escena como hija directa).
    pub world_translation: [f32; 3],
    pub world_rotation: [f32; 4],
    pub world_scale: [f32; 3],
    /// Matriz global acumulada (columnas de 4x4): exacta aunque haya
    /// cizalladura.
    pub world_matrix: [f32; 16],
    /// Material de la primitiva (índice a `ModelData::materials`), si tiene.
    pub material: Option<usize>,
    /// Imagen base color embebida del material (índice a `ModelData::images`).
    pub texture: Option<usize>,
}

/// Modelo cargado.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelData {
    pub primitives: Vec<PrimitiveData>,
    pub sub_meshes: Vec<SubMesh>,
    pub materials: Vec<MaterialData>,
    pub images: Vec<ImageData>,
    pub nodes: Vec<NodeData>,
    /// Piezas dibujables (una por primitiva de nodo), en orden de documento.
    pub pieces: Vec<ModelPiece>,
    /// AABB en espacio de mundo (min, max).
    pub aabb: (Vec3, Vec3),
    /// Tiempo (ms) de conversión/decodificación de imágenes a RGBA8.
    pub image_decode_ms: f32,
    /// Nº de imágenes decodificadas (solo base color referenciadas).
    pub images_decoded: usize,
}

impl ModelData {
    /// Matriz global acumulada del nodo de una primitiva (identidad si la
    /// primitiva no pertenece a ninguna pieza).
    pub fn primitive_world_matrix(&self, primitive: usize) -> Mat4 {
        self.pieces
            .iter()
            .find(|piece| piece.primitive == primitive)
            .map(|piece| Mat4::from_cols_array(&piece.world_matrix))
            .unwrap_or(Mat4::IDENTITY)
    }

    /// Material de una pieza, si su primitiva referencia uno válido.
    pub fn piece_material(&self, piece: &ModelPiece) -> Option<&MaterialData> {
        piece.material.and_then(|index| self.materials.get(index))
    }

    /// Imagen base color embebida de una pieza, si su material tiene una.
    pub fn piece_texture(&self, piece: &ModelPiece) -> Option<&ImageData> {
        piece.texture.and_then(|index| self.images.get(index))
    }
}

/// Errores de carga.
#[derive(Debug, Clone, PartialEq)]
pub enum AssetError {
    Io(String),
    Parse(String),
    UnsupportedExtension(String),
    UnsupportedImageFormat(String),
    MissingPositions,
    IndexOutOfRange,
    TextureTooLarge { width: u32, height: u32 },
    EmptyModel,
}

impl fmt::Display for AssetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AssetError::Io(m) => write!(f, "no se pudo leer el archivo: {m}"),
            AssetError::Parse(m) => write!(f, "glTF inválido: {m}"),
            AssetError::UnsupportedExtension(e) => {
                write!(f, "extensión requerida no soportada: {e}")
            }
            AssetError::UnsupportedImageFormat(m) => {
                write!(f, "formato de imagen no soportado: {m}")
            }
            AssetError::MissingPositions => write!(f, "una primitiva no tiene posiciones"),
            AssetError::IndexOutOfRange => write!(f, "un índice de vértice está fuera de rango"),
            AssetError::TextureTooLarge { width, height } => {
                write!(
                    f,
                    "textura demasiado grande: {width}x{height} (máx 8192 por lado)"
                )
            }
            AssetError::EmptyModel => write!(f, "el modelo no contiene primitivas"),
        }
    }
}

impl std::error::Error for AssetError {}

const MAX_TEXTURE_SIDE: u32 = 8192;

/// Valida el límite de tamaño de textura (8192 px/lado). Pura y testeable.
pub fn validate_texture_size(width: u32, height: u32) -> Result<(), AssetError> {
    if width > MAX_TEXTURE_SIDE || height > MAX_TEXTURE_SIDE {
        Err(AssetError::TextureTooLarge { width, height })
    } else {
        Ok(())
    }
}

/// Decodifica con cachÃ© opcional por contenido codificado + sRGB (D56).
fn decode_cached(raw: &[u8], mut cache: Option<&mut ImageCache>) -> Result<ImageData, AssetError> {
    match cache.as_mut() {
        Some(cache) => {
            let key = (raw.to_vec(), true);
            let handle = cache.try_get_or_insert_with(key, 0, || decode_image(raw))?;
            cache
                .get(&handle)
                .cloned()
                .ok_or(AssetError::Parse("imagen de cachÃ© inexistente".into()))
        }
        None => decode_image(raw),
    }
}
/// Decodifica una imagen (bytes crudos PNG/JPEG) a RGBA8, leyendo primero las
/// dimensiones por la cabecera y rechazando > 8192 por lado sin reservar memoria.
fn decode_image(raw: &[u8]) -> Result<ImageData, AssetError> {
    use std::io::Cursor;
    // Chequeo de cabecera ANTES de decodificar (evita reservar memoria para
    // texturas gigantes). PNG: IHDR en offset 16..24 (big-endian).
    if raw.len() >= 24 && &raw[0..8] == b"\x89PNG\r\n\x1a\n" {
        let width = u32::from_be_bytes(
            raw[16..20]
                .try_into()
                .map_err(|_| AssetError::Parse("PNG truncado".into()))?,
        );
        let height = u32::from_be_bytes(
            raw[20..24]
                .try_into()
                .map_err(|_| AssetError::Parse("PNG truncado".into()))?,
        );
        validate_texture_size(width, height)?;
    }
    let (width, height) = image::ImageReader::new(Cursor::new(raw))
        .with_guessed_format()
        .map_err(|e| {
            AssetError::UnsupportedImageFormat(format!("cabecera de imagen inválida: {e}"))
        })?
        .into_dimensions()
        .map_err(|e| {
            AssetError::UnsupportedImageFormat(format!("cabecera de imagen inválida: {e}"))
        })?;
    validate_texture_size(width, height)?;
    let decoded = image::ImageReader::new(Cursor::new(raw))
        .with_guessed_format()
        .map_err(|e| AssetError::UnsupportedImageFormat(format!("no se pudo decodificar: {e}")))?
        .decode()
        .map_err(|e| AssetError::UnsupportedImageFormat(format!("no se pudo decodificar: {e}")))?;
    Ok(ImageData {
        width,
        height,
        pixels: decoded.to_rgba8().into_raw(),
    })
}

/// Resuelve una URI de buffer (data-URI base64 o archivo externo relativo).
/// No permite salir del directorio del modelo.
fn resolve_uri(uri: &str, base: Option<&Path>) -> Result<Vec<u8>, AssetError> {
    if let Some(rest) = uri.strip_prefix("data:") {
        let b64 = rest.rsplit(',').next().unwrap_or(rest);
        return base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b64)
            .map_err(|e| AssetError::Parse(format!("data-URI base64 inválido: {e}")));
    }
    let base =
        base.ok_or_else(|| AssetError::Io("sin directorio base para buffer externo".into()))?;
    let path = base.join(uri);
    let canon_base = base
        .canonicalize()
        .map_err(|e| AssetError::Io(format!("directorio base no accesible: {e}")))?;
    let canon = path
        .canonicalize()
        .map_err(|e| AssetError::Io(format!("no se pudo resolver {}: {e}", path.display())))?;
    if !canon.starts_with(&canon_base) {
        return Err(AssetError::Io(format!(
            "el buffer '{}' sale del directorio del modelo",
            path.display()
        )));
    }
    std::fs::read(&canon).map_err(|e| AssetError::Io(format!("{}: {e}", canon.display())))
}

/// Carga un `.glb`/`.gltf` y devuelve `ModelData`.
///
/// Carga manual (sin `gltf::import`): parseo del contenedor GLB/JSON, resolución
/// propia de buffers y decodificación de imágenes bajo demanda (solo base color).
pub fn load_gltf(path: &Path) -> Result<ModelData, AssetError> {
    let bytes = std::fs::read(path)
        .map_err(|e| AssetError::Io(format!("no se pudo leer {}: {e}", path.display())))?;
    load_gltf_inner(&bytes, None, path.parent(), file_stem(path))
}

/// Decodifica un archivo de imagen (PNG/JPEG/WebP/TGA) a RGBA8: el
/// mismo decodificador que usan los modelos glTF.
pub fn load_image(path: &Path) -> Result<ImageData, AssetError> {
    let raw = std::fs::read(path)
        .map_err(|error| AssetError::Io(format!("{}: {error}", path.display())))?;
    decode_image(&raw)
}

/// Igual que `load_image`, pero a partir de bytes ya leídos en memoria
/// (p. ej. de un `.zpak`), sin tocar el disco.
pub fn load_image_from_bytes(raw: &[u8]) -> Result<ImageData, AssetError> {
    decode_image(raw)
}

/// Igual que `load_gltf`, pero reutiliza imÃ¡genes ya decodificadas por hash
/// del contenido codificado (PNG/JPEG) + sRGB. Evita decodificar de nuevo.
pub fn load_gltf_cached(path: &Path, cache: &mut ImageCache) -> Result<ModelData, AssetError> {
    let bytes = std::fs::read(path)
        .map_err(|e| AssetError::Io(format!("no se pudo leer {}: {e}", path.display())))?;
    load_gltf_inner(&bytes, Some(cache), path.parent(), file_stem(path))
}

/// Igual que `load_gltf_cached`, pero a partir de bytes ya leídos en memoria
/// (p. ej. de un `.zpak`), sin tocar el disco. `base_dir` es el directorio
/// usado para resolver buffers externos (puede ser `None` si no los hay).
pub fn load_gltf_from_bytes(
    bytes: &[u8],
    cache: &mut ImageCache,
    base_dir: Option<&Path>,
) -> Result<ModelData, AssetError> {
    load_gltf_inner(bytes, Some(cache), base_dir, "")
}

/// Igual que `load_gltf_from_bytes`, pero con el nombre del archivo (sin
/// extensión) para nombrar las piezas de nodos sin nombre (`<stem>_sub_<n>`).
pub fn load_gltf_from_bytes_named(
    bytes: &[u8],
    cache: &mut ImageCache,
    base_dir: Option<&Path>,
    file_stem: &str,
) -> Result<ModelData, AssetError> {
    load_gltf_inner(bytes, Some(cache), base_dir, file_stem)
}

fn file_stem(path: &Path) -> &str {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("")
}

fn load_gltf_inner(
    bytes: &[u8],
    mut cache: Option<&mut ImageCache>,
    base_dir: Option<&Path>,
    fallback_stem: &str,
) -> Result<ModelData, AssetError> {
    // GLB (magic "glTF") vs JSON.
    let (json, bin): (Vec<u8>, Option<Vec<u8>>) = if bytes.len() >= 4 && &bytes[0..4] == b"glTF" {
        let glb = gltf::binary::Glb::from_slice(bytes)
            .map_err(|e| AssetError::Parse(format!("GLB inválido: {e}")))?;
        (glb.json.into_owned(), glb.bin.map(|b| b.into_owned()))
    } else {
        (bytes.to_vec(), None)
    };
    // extensiones requeridas no soportadas → error claro (escaneo del JSON antes
    // de parsear, porque `gltf` valida y aborta con un error genérico).
    let json_str = String::from_utf8_lossy(&json);
    if let Some(pos) = json_str.find("\"extensionsRequired\"") {
        let rest = &json_str[pos..];
        if let Some(start) = rest.find('[')
            && let Some(end) = rest[start..].find(']')
        {
            let arr = &rest[start + 1..start + end];
            for entry in arr.split(',') {
                let name = entry.trim().trim_matches('"').trim();
                if name.is_empty() {
                    continue;
                }
                if name != "KHR_materials_pbrSpecularGlossiness" {
                    return Err(AssetError::UnsupportedExtension(name.to_string()));
                }
            }
        }
    }
    let document = gltf::Gltf::from_slice(&json).map_err(|e| AssetError::Parse(e.to_string()))?;

    // Resolución propia de buffers (GLB blob, data-URI, archivo externo relativo).
    let base = base_dir;
    let mut buffers: Vec<Vec<u8>> = Vec::with_capacity(document.buffers().len());
    for buffer in document.buffers() {
        let data = match buffer.source() {
            gltf::buffer::Source::Bin => bin
                .clone()
                .ok_or_else(|| AssetError::Parse("falta el blob binario del GLB".into()))?,
            gltf::buffer::Source::Uri(uri) => resolve_uri(uri, base)?,
        };
        buffers.push(data);
    }
    let get_buffer = |buffer: gltf::Buffer| buffers.get(buffer.index()).map(|v| v.as_slice());

    // Materiales.
    let mut materials = Vec::new();
    let mut warned_double = false;
    for material in document.materials() {
        let pbr = material.pbr_metallic_roughness();
        let mut base_color_texture = pbr
            .base_color_texture()
            .map(|info| info.texture().source().index());
        let mut metallic_roughness_texture = pbr
            .metallic_roughness_texture()
            .map(|info| info.texture().source().index());
        let normal_texture = material
            .normal_texture()
            .map(|info| info.texture().source().index());
        let occlusion_texture = material
            .occlusion_texture()
            .map(|info| info.texture().source().index());
        let emissive_texture = material
            .emissive_texture()
            .map(|info| info.texture().source().index());
        let alpha_mode = match material.alpha_mode() {
            gltf::material::AlphaMode::Opaque => MaterialAlphaMode::Opaque,
            gltf::material::AlphaMode::Mask => MaterialAlphaMode::Mask,
            gltf::material::AlphaMode::Blend => MaterialAlphaMode::Blend,
        };
        let alpha_cutoff = material.alpha_cutoff().unwrap_or(0.5);
        let double_sided = material.double_sided();
        if double_sided {
            warned_double = true;
        }
        let mut base_color_factor = pbr.base_color_factor();
        let mut metallic_factor = pbr.metallic_factor();
        let mut roughness_factor = pbr.roughness_factor();
        let normal_scale = material.normal_texture().map(|i| i.scale()).unwrap_or(1.0);
        let occlusion_strength = material
            .occlusion_texture()
            .map(|i| i.strength())
            .unwrap_or(1.0);
        let emissive_factor = material.emissive_factor();
        let emissive_strength = material.emissive_strength().unwrap_or(1.0);
        // KHR_materials_pbrSpecularGlossiness se conserva fielmente (D160):
        // el difuso reemplaza el albedo, F0 = specular y rugosidad =
        // 1 - glossiness; el mapa metallic/roughness deja de aplicarse. El
        // shader usa specular_factor/glossiness_factor en vez de degradar a
        // metálico/rugosidad.
        let (spec_gloss, specular_factor, glossiness_factor, specular_glossiness_texture) =
            if let Some(sg) = material.pbr_specular_glossiness() {
                base_color_factor = sg.diffuse_factor();
                metallic_factor = 0.0;
                roughness_factor = 1.0 - sg.glossiness_factor();
                if let Some(info) = sg.diffuse_texture() {
                    base_color_texture = Some(info.texture().source().index());
                }
                metallic_roughness_texture = None;
                (
                    true,
                    sg.specular_factor(),
                    sg.glossiness_factor(),
                    sg.specular_glossiness_texture()
                        .map(|info| info.texture().source().index()),
                )
            } else {
                (false, [0.04; 3], 1.0, None)
            };
        materials.push(MaterialData {
            base_color_factor,
            base_color_texture,
            metallic_factor,
            roughness_factor,
            metallic_roughness_texture,
            normal_texture,
            normal_scale,
            occlusion_texture,
            occlusion_strength,
            emissive_texture,
            emissive_factor,
            emissive_strength,
            spec_gloss,
            specular_factor,
            glossiness_factor,
            specular_glossiness_texture,
            alpha_mode,
            alpha_cutoff,
            double_sided,
        });
    }

    // Nodos: metadatos por índice de documento.
    let node_count = document.nodes().len();
    let mut names: Vec<String> = vec![String::new(); node_count];
    let mut local: Vec<Mat4> = vec![Mat4::IDENTITY; node_count];
    let mut parents: Vec<Option<usize>> = vec![None; node_count];
    let mut mesh_of: Vec<Option<gltf::Mesh>> = vec![None; node_count];
    for node in document.nodes() {
        let idx = node.index();
        let name = node.name().unwrap_or("").to_string();
        names[idx] = if name.is_empty() {
            if fallback_stem.is_empty() {
                format!("sub_{idx}")
            } else {
                format!("{fallback_stem}_sub_{idx}")
            }
        } else {
            name
        };
        let m = node.transform().matrix();
        local[idx] = Mat4::from_cols_array_2d(&m);
        mesh_of[idx] = node.mesh();
        for child in node.children() {
            parents[child.index()] = Some(idx);
        }
    }

    // Transformaciones globales (propagación topológica iterativa).
    let mut global = local.clone();
    for _ in 0..=node_count {
        let mut changed = false;
        for i in 0..node_count {
            let parent_global = parents[i].map(|p| global[p]).unwrap_or(Mat4::IDENTITY);
            let new = parent_global * local[i];
            if !new.abs_diff_eq(global[i], 1e-6) {
                global[i] = new;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    // Primitivas (solo triángulos) + primitivas por nodo. La geometría se
    // conserva en espacio local del nodo: la transform (local o acumulada)
    // viaja aparte en `NodeData`/`ModelPiece`, nunca horneada dos veces.
    let mut primitives: Vec<PrimitiveData> = Vec::new();
    let mut primitive_materials: Vec<Option<usize>> = Vec::new();
    let mut node_prims: Vec<Vec<usize>> = vec![Vec::new(); node_count];
    let mut skipped_modes = 0usize;
    let mut warned_vertex_color = false;
    let mut used_materials: std::collections::BTreeSet<usize> = std::collections::BTreeSet::new();
    for node_idx in 0..node_count {
        let Some(mesh) = mesh_of[node_idx].clone() else {
            continue;
        };
        for primitive in mesh.primitives() {
            if primitive.mode() != gltf::mesh::Mode::Triangles {
                skipped_modes += 1;
                continue;
            }
            let reader = primitive.reader(&get_buffer);
            // COLOR_0 se ignora: el renderer solo usa color del material (D49).
            if reader.read_colors(0).is_some() {
                warned_vertex_color = true;
            }
            let positions: Vec<[f32; 3]> = reader
                .read_positions()
                .map(|it| it.collect())
                .unwrap_or_default();
            if positions.is_empty() {
                return Err(AssetError::MissingPositions);
            }
            let normals: Vec<[f32; 3]> = reader
                .read_normals()
                .map(|it| it.collect())
                .unwrap_or_default();
            let uvs: Vec<[f32; 2]> = match reader.read_tex_coords(0) {
                Some(gltf::mesh::util::ReadTexCoords::F32(it)) => it.collect(),
                _ => Vec::new(),
            };
            let tangents_raw: Vec<[f32; 4]> = reader
                .read_tangents()
                .map(|it| it.collect())
                .unwrap_or_default();
            let indices: Vec<u32> = match reader.read_indices() {
                Some(gltf::mesh::util::ReadIndices::U8(it)) => it.map(|i| i as u32).collect(),
                Some(gltf::mesh::util::ReadIndices::U16(it)) => it.map(|i| i as u32).collect(),
                Some(gltf::mesh::util::ReadIndices::U32(it)) => it.collect(),
                None => (0..positions.len() as u32).collect(),
            };
            // Normales planas si faltan.
            let normals = if normals.len() == positions.len() {
                normals
            } else {
                flat_normals(&positions, &indices)
            };
            // UV por defecto (0,0).
            let uvs = if uvs.len() == positions.len() {
                uvs
            } else {
                vec![[0.0, 0.0]; positions.len()]
            };
            // Índices en rango.
            if let Some(&bad) = indices.iter().find(|&&i| i as usize >= positions.len()) {
                let _ = bad;
                return Err(AssetError::IndexOutOfRange);
            }
            let material_index = primitive.material().index();
            if let Some(m) = material_index {
                used_materials.insert(m);
            }
            let material = material_index.unwrap_or(0);
            let tangents = if tangents_raw.len() == positions.len() {
                tangents_raw
            } else {
                vec![[1.0, 0.0, 0.0, 1.0]; positions.len()]
            };
            node_prims[node_idx].push(primitives.len());
            primitive_materials.push(material_index);
            primitives.push(PrimitiveData {
                positions,
                normals,
                uvs,
                tangents,
                indices,
                material,
            });
        }
    }

    if primitives.is_empty() {
        return Err(AssetError::EmptyModel);
    }

    // Decodificación de imágenes BAJO DEMANDA: solo las base color de materiales
    // usados. Se leen las dimensiones por la cabecera antes de reservar memoria.
    let t_img = std::time::Instant::now();
    let mut used_images: std::collections::BTreeSet<usize> = std::collections::BTreeSet::new();
    for &m in &used_materials {
        if let Some(img) = materials[m].base_color_texture {
            used_images.insert(img);
        }
        if let Some(img) = materials[m].normal_texture {
            used_images.insert(img);
        }
        if let Some(img) = materials[m].metallic_roughness_texture {
            used_images.insert(img);
        }
        if let Some(img) = materials[m].occlusion_texture {
            used_images.insert(img);
        }
        if let Some(img) = materials[m].emissive_texture {
            used_images.insert(img);
        }
    }
    let mut image_map: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
    let mut images: Vec<ImageData> = Vec::new();
    for (new_idx, &old_idx) in used_images.iter().enumerate() {
        let image = document
            .images()
            .nth(old_idx)
            .ok_or_else(|| AssetError::Parse("índice de imagen inexistente".into()))?;
        match image.source() {
            gltf::image::Source::View { view, .. } => {
                let buf = &buffers[view.buffer().index()];
                let start = view.offset();
                let end = start + view.length();
                let raw = buf.get(start..end).ok_or(AssetError::IndexOutOfRange)?;
                let image = decode_cached(raw, cache.as_deref_mut())?;
                images.push(image);
            }
            gltf::image::Source::Uri { uri, .. } => {
                let data = resolve_uri(uri, base)?;
                let image = decode_cached(&data, cache.as_deref_mut())?;
                images.push(image);
            }
        }
        image_map.insert(old_idx, new_idx);
    }
    let image_decode_ms = t_img.elapsed().as_secs_f32() * 1000.0;
    // Remapea los índices de imagen de los materiales al vector compacto.
    for material in &mut materials {
        if let Some(old) = material.base_color_texture {
            material.base_color_texture = image_map.get(&old).copied();
        }
        if let Some(old) = material.normal_texture {
            material.normal_texture = image_map.get(&old).copied();
        }
        if let Some(old) = material.metallic_roughness_texture {
            material.metallic_roughness_texture = image_map.get(&old).copied();
        }
        if let Some(old) = material.occlusion_texture {
            material.occlusion_texture = image_map.get(&old).copied();
        }
        if let Some(old) = material.emissive_texture {
            material.emissive_texture = image_map.get(&old).copied();
        }
    }

    // AABB en mundo + aviso de escala negativa.
    let mut min = Vec3::splat(f32::MAX);
    let mut max = Vec3::splat(f32::MIN);
    let mut warned_negative_scale = false;
    let mut negative_scale_node = String::new();
    for i in 0..node_count {
        let (scale, _, _) = global[i].to_scale_rotation_translation();
        if scale.x * scale.y * scale.z < 0.0 {
            warned_negative_scale = true;
            if negative_scale_node.is_empty() {
                negative_scale_node = names[i].clone();
            }
        }
        for &p in &node_prims[i] {
            let prim = &primitives[p];
            for &pos in &prim.positions {
                let world = global[i].transform_point3(Vec3::from(pos));
                min = min.min(world);
                max = max.max(world);
            }
        }
    }

    // Piezas dibujables: una por primitiva de nodo, con su nombre, TRS local
    // y acumulado, matriz global exacta, material e imagen base color.
    let mut pieces: Vec<ModelPiece> = Vec::new();
    for i in 0..node_count {
        let (local_scale, local_rotation, local_translation) =
            local[i].to_scale_rotation_translation();
        let (world_scale, world_rotation, world_translation) =
            global[i].to_scale_rotation_translation();
        for &p in &node_prims[i] {
            let material = primitive_materials.get(p).copied().flatten();
            let texture = material.and_then(|m| materials.get(m)?.base_color_texture);
            pieces.push(ModelPiece {
                node: i,
                primitive: p,
                name: names[i].clone(),
                translation: local_translation.to_array(),
                rotation: local_rotation.to_array(),
                scale: local_scale.to_array(),
                world_translation: world_translation.to_array(),
                world_rotation: world_rotation.to_array(),
                world_scale: world_scale.to_array(),
                world_matrix: global[i].to_cols_array(),
                material,
                texture,
            });
        }
    }

    // Un único aviso resumido.
    let mut notes: Vec<String> = Vec::new();
    if document.animations().len() > 0 {
        notes.push("animación".into());
    }
    if document.skins().len() > 0 {
        notes.push("skins".into());
    }
    if document.cameras().len() > 0 {
        notes.push("cámara".into());
    }
    if skipped_modes > 0 {
        notes.push("primitivas no-triángulo".into());
    }
    if warned_vertex_color {
        notes.push("vertex color (COLOR_0)".into());
    }
    if warned_double {
        notes.push("doubleSided".into());
    }
    if warned_negative_scale {
        notes.push(format!(
            "escala con determinante negativo (nodo '{}')",
            negative_scale_node
        ));
    }
    if !notes.is_empty() {
        gn_log::warn!("glTF: se ignoran (resumen): {}", notes.join(", "));
    }

    let images_decoded = images.len();
    let mut sub_meshes: Vec<SubMesh> = Vec::with_capacity(primitives.len());
    let mut _offset = 0u32;
    for prim in &primitives {
        sub_meshes.push(SubMesh {
            index_offset: _offset,
            index_count: prim.indices.len() as u32,
            material_index: prim.material,
        });
        _offset += prim.indices.len() as u32;
    }
    Ok(ModelData {
        primitives,
        sub_meshes,
        materials,
        images,
        nodes: (0..node_count)
            .map(|i| NodeData {
                name: names[i].clone(),
                parent: parents[i],
                translation: local[i].to_scale_rotation_translation().2.to_array(),
                rotation: local[i].to_scale_rotation_translation().1.to_array(),
                scale: local[i].to_scale_rotation_translation().0.to_array(),
                primitives: node_prims[i].clone(),
            })
            .collect(),
        pieces,
        aabb: (min, max),
        image_decode_ms,
        images_decoded,
    })
}

/// Normales planas por cara a partir de posiciones e índices.
fn flat_normals(positions: &[[f32; 3]], indices: &[u32]) -> Vec<[f32; 3]> {
    let mut normals = vec![[0.0f32; 3]; positions.len()];
    for tri in indices.chunks(3) {
        if tri.len() < 3 {
            continue;
        }
        let (a, b, c) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
        if a >= positions.len() || b >= positions.len() || c >= positions.len() {
            continue;
        }
        let pa = Vec3::from(positions[a]);
        let pb = Vec3::from(positions[b]);
        let pc = Vec3::from(positions[c]);
        let n = (pb - pa).cross(pc - pa).normalize_or_zero();
        for &idx in &[a, b, c] {
            normals[idx] = n.to_array();
        }
    }
    // Cualquier vértice sin normal (no referenciado) → +Y.
    for n in &mut normals {
        if n == &[0.0, 0.0, 0.0] {
            *n = [0.0, 1.0, 0.0];
        }
    }
    normals
}

/// ¿La imagen RGBA8 es completamente opaca (alpha == 255 en todos los
/// píxeles)?
pub fn is_opaque(rgba: &[u8]) -> bool {
    rgba.chunks_exact(4).all(|pixel| pixel[3] == 255)
}

/// Genera la cadena de mipmaps (filtro caja) de una imagen RGBA8.
pub fn generate_mipmaps(rgba: &[u8], width: u32, height: u32) -> Vec<(Vec<u8>, u32, u32)> {
    let mut levels = vec![(rgba.to_vec(), width, height)];
    let mut current_width = width;
    let mut current_height = height;
    while current_width > 1 || current_height > 1 {
        let next_width = (current_width / 2).max(1);
        let next_height = (current_height / 2).max(1);
        let (pixels, w, h) = downscale_rgba(
            &levels.last().unwrap().0,
            current_width,
            current_height,
            next_width,
            next_height,
        );
        levels.push((pixels, w, h));
        current_width = w;
        current_height = h;
        if current_width == 1 && current_height == 1 {
            break;
        }
    }
    levels
}

fn downscale_rgba(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
) -> (Vec<u8>, u32, u32) {
    let mut out = vec![0u8; (dst_w * dst_h * 4) as usize];
    for y in 0..dst_h {
        for x in 0..dst_w {
            let mut r = 0u32;
            let mut g = 0u32;
            let mut b = 0u32;
            let mut a = 0u32;
            let mut count = 0u32;
            for dy in 0..2u32 {
                for dx in 0..2u32 {
                    let sx = (2 * x + dx).min(src_w - 1);
                    let sy = (2 * y + dy).min(src_h - 1);
                    let idx = ((sy * src_w + sx) * 4) as usize;
                    r += src[idx] as u32;
                    g += src[idx + 1] as u32;
                    b += src[idx + 2] as u32;
                    a += src[idx + 3] as u32;
                    count += 1;
                }
            }
            let idx = ((y * dst_w + x) * 4) as usize;
            out[idx] = (r / count) as u8;
            out[idx + 1] = (g / count) as u8;
            out[idx + 2] = (b / count) as u8;
            out[idx + 3] = (a / count) as u8;
        }
    }
    (out, dst_w, dst_h)
}

/// Comprime una imagen RGBA8 a bloques GPU (BC1 si es opaca, BC3 si tiene
/// transparencia). Devuelve `None` si las dimensiones son < 64 (no vale la
/// pena comprimir).
pub fn compress_image(rgba: &[u8], width: u32, height: u32) -> Option<CompressedTextureData> {
    if width < 64 || height < 64 {
        return None;
    }
    if rgba.len() != (width * height * 4) as usize {
        return None;
    }
    let opaque = is_opaque(rgba);
    let (format, tex_format) = if opaque {
        (CompressedTextureFormat::Bc1Srgb, texpresso::Format::Bc1)
    } else {
        (CompressedTextureFormat::Bc3Srgb, texpresso::Format::Bc3)
    };
    let params = texpresso::Params::default();
    let levels = generate_mipmaps(rgba, width, height);
    let mut mips = Vec::with_capacity(levels.len());
    for (data, w, h) in levels {
        let size = tex_format.compressed_size(w as usize, h as usize);
        let mut buf = vec![0u8; size];
        tex_format.compress(&data, w as usize, h as usize, params, &mut buf);
        mips.push(CompressedMip {
            width: w,
            height: h,
            data: buf,
        });
    }
    Some(CompressedTextureData {
        width,
        height,
        format,
        mips,
    })
}

/// Serializa una textura comprimida al formato `.ztex`.
pub fn ztex_to_bytes(data: &CompressedTextureData) -> Vec<u8> {
    let format_id: u32 = match data.format {
        CompressedTextureFormat::Bc1Srgb => 0,
        CompressedTextureFormat::Bc3Srgb => 1,
        CompressedTextureFormat::Bc7Srgb => 2,
        CompressedTextureFormat::Bc1Unorm => 3,
        CompressedTextureFormat::Bc3Unorm => 4,
        CompressedTextureFormat::Bc7Unorm => 5,
    };
    // Calcular offset de la sección de datos.
    let table_size = data.mips.len() * 8;
    let header_size = 4 + 4 + 4 + 4 + 4 + 4 + table_size; // magic, version, w, h, format, mip_count, table
    let mut offsets = Vec::with_capacity(data.mips.len());
    let mut cursor = header_size as u32;
    for mip in &data.mips {
        offsets.push((cursor, mip.data.len() as u32));
        cursor += mip.data.len() as u32;
    }
    let mut out = Vec::with_capacity(cursor as usize);
    out.extend_from_slice(b"ZTEX");
    out.extend_from_slice(&1u32.to_le_bytes()); // version
    out.extend_from_slice(&data.width.to_le_bytes());
    out.extend_from_slice(&data.height.to_le_bytes());
    out.extend_from_slice(&format_id.to_le_bytes());
    out.extend_from_slice(&(data.mips.len() as u32).to_le_bytes());
    for (offset, len) in &offsets {
        out.extend_from_slice(&offset.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
    }
    for mip in &data.mips {
        out.extend_from_slice(&mip.data);
    }
    out
}

/// Deserializa una textura comprimida desde bytes `.ztex`.
pub fn ztex_from_bytes(bytes: &[u8]) -> Result<CompressedTextureData, AssetError> {
    if bytes.len() < 24 || &bytes[0..4] != b"ZTEX" {
        return Err(AssetError::Parse("magia .ztex inválida".into()));
    }
    let version = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
    if version != 1 {
        return Err(AssetError::Parse(format!(
            "versión .ztex {version} no soportada"
        )));
    }
    let width = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
    let height = u32::from_le_bytes(bytes[12..16].try_into().unwrap());
    let format_id = u32::from_le_bytes(bytes[16..20].try_into().unwrap());
    let format = match format_id {
        0 => CompressedTextureFormat::Bc1Srgb,
        1 => CompressedTextureFormat::Bc3Srgb,
        2 => CompressedTextureFormat::Bc7Srgb,
        3 => CompressedTextureFormat::Bc1Unorm,
        4 => CompressedTextureFormat::Bc3Unorm,
        5 => CompressedTextureFormat::Bc7Unorm,
        other => {
            return Err(AssetError::Parse(format!(
                "formato .ztex desconocido: {other}"
            )));
        }
    };
    let mip_count = u32::from_le_bytes(bytes[20..24].try_into().unwrap()) as usize;
    let table_start = 24usize;
    let table_end = table_start + mip_count * 8;
    if bytes.len() < table_end {
        return Err(AssetError::Parse(".ztex truncado (tabla)".into()));
    }
    let mut mips = Vec::with_capacity(mip_count);
    for i in 0..mip_count {
        let off = table_start + i * 8;
        let offset = u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap()) as usize;
        let len = u32::from_le_bytes(bytes[off + 4..off + 8].try_into().unwrap()) as usize;
        if offset + len > bytes.len() {
            return Err(AssetError::Parse(".ztex truncado (mip)".into()));
        }
        // Las dimensiones de cada mip se derivan dividiendo por 2.
        let mip_w = (width >> i as u32).max(1);
        let mip_h = (height >> i as u32).max(1);
        mips.push(CompressedMip {
            width: mip_w,
            height: mip_h,
            data: bytes[offset..offset + len].to_vec(),
        });
    }
    Ok(CompressedTextureData {
        width,
        height,
        format,
        mips,
    })
}

/// Alias de compatibilidad (D155): malla importada con sub-mallas por material.
pub type ImportedMesh = ModelData;
/// Alias de compatibilidad (D155): material importado de glTF.
pub type ImportedMaterial = MaterialData;

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Write;

    fn temp_file(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let mut path = std::env::temp_dir();
        path.push(format!("gn_asset_{name}_{}.gltf", std::process::id()));
        let mut f = fs::File::create(&path).unwrap();
        f.write_all(bytes).unwrap();
        path
    }

    fn data_uri(bytes: &[u8]) -> String {
        use base64::Engine;
        let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
        format!("data:application/octet-stream;base64,{b64}")
    }

    // Capturador de WARN con `with_default` + `Layer` (deuda 3c.4.1a).
    use std::fmt::Debug;
    use std::sync::{Arc, Mutex};
    use tracing::{Event, Level, Subscriber};
    use tracing_subscriber::layer::{Context, Layer, SubscriberExt};

    #[derive(Clone, Default)]
    struct WarnCapture(Arc<Mutex<Vec<String>>>);

    struct MsgVisitor(String);

    impl tracing::field::Visit for MsgVisitor {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn Debug) {
            if field.name() == "message" {
                self.0 = format!("{value:?}");
            }
        }
    }

    impl<S: Subscriber> Layer<S> for WarnCapture {
        fn on_event(&self, event: &Event, _ctx: Context<S>) {
            if *event.metadata().level() == Level::WARN {
                let mut visitor = MsgVisitor(String::new());
                event.record(&mut visitor);
                self.0.lock().unwrap().push(visitor.0);
            }
        }
    }

    fn captured_warns<T>(f: impl FnOnce() -> T) -> (T, Vec<String>) {
        let capture = WarnCapture::default();
        let subscriber = tracing_subscriber::registry().with(capture.clone());
        let value = tracing::subscriber::with_default(subscriber, f);
        let messages = capture.0.lock().unwrap().clone();
        (value, messages)
    }

    /// glTF mínimo con un triángulo (posiciones + índices u16) y buffer embebido.
    fn tri_gltf(positions: &[f32], indices_u16: &[u16], extra: &str) -> String {
        let mut bin: Vec<u8> = Vec::new();
        for p in positions {
            bin.extend_from_slice(&p.to_le_bytes());
        }
        for i in indices_u16 {
            bin.extend_from_slice(&i.to_le_bytes());
        }
        let uri = data_uri(&bin);
        let pos_bytes = positions.len() * 4;
        let idx_bytes = indices_u16.len() * 2;
        format!(
            r#"{{"asset":{{"version":"2.0"}}{extra},
            "buffers":[{{"uri":"{uri}","byteLength":{}}}],
            "bufferViews":[
              {{"buffer":0,"byteOffset":0,"byteLength":{pos_bytes},"target":34962}},
              {{"buffer":0,"byteOffset":{pos_bytes},"byteLength":{idx_bytes},"target":34963}}
            ],
            "accessors":[
              {{"bufferView":0,"componentType":5126,"count":{},"type":"VEC3","min":[0,0,0],"max":[1,1,1]}},
              {{"bufferView":1,"componentType":5123,"count":{},"type":"SCALAR"}}
            ],
            "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"indices":1}}]}}],
            "nodes":[{{"mesh":0}}],"scenes":[{{"nodes":[0]}}],"scene":0}}"#,
            bin.len(),
            positions.len() / 3,
            indices_u16.len(),
        )
    }

    #[test]
    fn triangle_without_indices() {
        // Sin accessor de índices → genera 0..n.
        let gltf = r#"{"asset":{"version":"2.0"},
            "buffers":[{"uri":"DATA","byteLength":36}],
            "bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":36,"target":34962}],
            "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,1]}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
            "nodes":[{"mesh":0}],"scenes":[{"nodes":[0]}],"scene":0}"#;
        let mut bin = Vec::new();
        for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for v in p {
                bin.extend_from_slice(&v.to_le_bytes());
            }
        }
        let gltf = gltf.replace("DATA", &data_uri(&bin));
        let path = temp_file("noind", gltf.as_bytes());
        let model = load_gltf(&path).unwrap();
        assert_eq!(model.primitives.len(), 1);
        assert_eq!(model.primitives[0].indices, vec![0, 1, 2]);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn u16_indices() {
        let gltf = tri_gltf(
            &[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            &[0, 1, 2],
            "",
        );
        let path = temp_file("u16", gltf.as_bytes());
        let model = load_gltf(&path).unwrap();
        assert_eq!(model.primitives[0].indices, vec![0, 1, 2]);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn missing_normals_are_flat_and_unit() {
        let gltf = tri_gltf(
            &[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            &[0, 1, 2],
            "",
        );
        let path = temp_file("nonorm", gltf.as_bytes());
        let model = load_gltf(&path).unwrap();
        for n in &model.primitives[0].normals {
            assert!(
                (Vec3::from(*n).length() - 1.0).abs() < 1e-4,
                "normal no unitaria: {n:?}"
            );
        }
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn hierarchy_world_matrix() {
        // Padre en (1,0,0) rotado 90°Y; hijo en (1,0,0) local.
        // Mundial esperado del hijo: (1,0,0) + R_y(90)·(1,0,0) = (1,0,-1).
        let gltf = r#"{"asset":{"version":"2.0"},
            "buffers":[{"uri":"DATA","byteLength":36}],
            "bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":36,"target":34962}],
            "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,1]}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
            "nodes":[
              {"mesh":0,"translation":[1,0,0],"rotation":[0,0.7071068,0,0.7071068],"children":[1]},
              {"translation":[1,0,0]}
            ],"scenes":[{"nodes":[0]}],"scene":0}"#;
        let mut bin = Vec::new();
        for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for v in p {
                bin.extend_from_slice(&v.to_le_bytes());
            }
        }
        let gltf = gltf.replace("DATA", &data_uri(&bin));
        let path = temp_file("hier", gltf.as_bytes());
        let model = load_gltf(&path).unwrap();
        // La entidad del hijo (nodo 1) tiene TRS local (1,0,0); su global se
        // obtiene propagando. Verificamos la propagación con gn-math.
        let parent = &model.nodes[0];
        let child = &model.nodes[1];
        assert_eq!(child.parent, Some(0));
        let parent_mat = Mat4::from_scale_rotation_translation(
            Vec3::from(parent.scale),
            gn_math::Quat::from_array(parent.rotation),
            Vec3::from(parent.translation),
        );
        let child_local = Mat4::from_translation(Vec3::from(child.translation));
        let world = parent_mat * child_local;
        let pos = world.transform_point3(Vec3::ZERO);
        assert!(
            (pos - Vec3::new(1.0, 0.0, -1.0)).length() < 1e-3,
            "mundo={pos:?}"
        );
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn embedded_png_image() {
        // PNG 1x1 rojo generado con el crate `image` (fiable) y embebido.
        use std::io::Cursor;
        let img = image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 0, 0, 255]));
        let mut png_bytes = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut png_bytes, image::ImageFormat::Png)
            .unwrap();
        let png = png_bytes.into_inner();
        // Decodificación directa (cabecera + RGBA8).
        let img = decode_image(&png).expect("decode de PNG 1x1");
        assert_eq!((img.width, img.height), (1, 1));
        assert_eq!(img.pixels.len(), 4);
    }

    #[test]
    fn truncated_file_errors() {
        let path = temp_file("trunc", b"{\"asset\":");
        assert!(matches!(load_gltf(&path), Err(AssetError::Parse(_))));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn index_out_of_range_errors() {
        let gltf = tri_gltf(
            &[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            &[0, 1, 5],
            "",
        );
        let path = temp_file("oor", gltf.as_bytes());
        assert!(matches!(load_gltf(&path), Err(AssetError::IndexOutOfRange)));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn unsupported_required_extension_errors() {
        let gltf = tri_gltf(
            &[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            &[0, 1, 2],
            r#","extensionsRequired":["KHR_draco_mesh_compression"]"#,
        );
        let path = temp_file("ext", gltf.as_bytes());
        assert!(matches!(
            load_gltf(&path),
            Err(AssetError::UnsupportedExtension(_))
        ));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn external_buffer_path_escape_rejected() {
        // Buffer externo que intenta salir del directorio del modelo.
        let base = std::env::temp_dir().join(format!("gn_escape_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        // Archivo FUERA del directorio del modelo.
        let outside = std::env::temp_dir().join(format!("gn_outside_{}.bin", std::process::id()));
        fs::write(&outside, vec![0u8; 36]).unwrap();
        for uri in ["../x.bin", "..\\x.bin", "C:\\x.bin", "%2e%2e/x.bin"] {
            let gltf = format!(
                r#"{{"asset":{{"version":"2.0"}},"buffers":[{{"uri":"{uri}","byteLength":36}}]}}"#
            );
            let path = base.join("m.gltf");
            fs::write(&path, &gltf).unwrap();
            assert!(
                load_gltf(&path).is_err(),
                "la URI '{uri}' debe rechazarse (no leer fuera del directorio)"
            );
        }
        let _ = fs::remove_file(&outside);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn decode_image_rejects_8193_header_without_decoding() {
        // PNG con IHDR 8193x1 y datos truncados: TextureTooLarge antes de decodificar.
        let mut png = vec![
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, // firma
            0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, // IHDR len + tipo
            0x00, 0x00, 0x20, 0x01, // width = 8193
            0x00, 0x00, 0x00, 0x01, // height = 1
            0x08, 0x06, 0x00, 0x00, 0x00, // resto IHDR
            0x00, 0x00, 0x00, 0x00, // CRC (dummy)
        ];
        png.truncate(33); // sin IDAT (datos truncados)
        assert!(matches!(
            decode_image(&png),
            Err(AssetError::TextureTooLarge { .. })
        ));
    }

    #[test]
    fn images_decoded_counts_only_referenced() {
        // .glb en memoria con 3 imágenes y 1 referenciada como base color.
        // Se construye como .gltf con 3 data-URIs; solo la base color se decodifica.
        use std::io::Cursor;
        let mk_png = |rgb: [u8; 3]| -> String {
            let img =
                image::RgbaImage::from_pixel(1, 1, image::Rgba([rgb[0], rgb[1], rgb[2], 255]));
            let mut b = Cursor::new(Vec::new());
            image::DynamicImage::ImageRgba8(img)
                .write_to(&mut b, image::ImageFormat::Png)
                .unwrap();
            data_uri(&b.into_inner())
        };
        let img0 = mk_png([255, 0, 0]);
        let img1 = mk_png([0, 255, 0]);
        let img2 = mk_png([0, 0, 255]);
        // Buffer de 36 bytes (3 vértices) data-URI.
        let mut bin = Vec::new();
        for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for v in p {
                bin.extend_from_slice(&v.to_le_bytes());
            }
        }
        let buf = data_uri(&bin);
        let gltf = format!(
            r#"{{"asset":{{"version":"2.0"}},
            "buffers":[{{"uri":"{buf}","byteLength":36}}],
            "bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":36,"target":34962}}],
            "accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,1]}}],
            "images":[{{"uri":"{img0}"}},{{"uri":"{img1}"}},{{"uri":"{img2}"}}],
            "textures":[{{"source":0}}],
            "materials":[{{"pbrMetallicRoughness":{{"baseColorTexture":{{"index":0}}}}}}],
            "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"material":0}}]}}],
            "nodes":[{{"mesh":0}}],"scenes":[{{"nodes":[0]}}],"scene":0}}"#
        );
        let path = temp_file("3img", gltf.as_bytes());
        let model = load_gltf(&path).unwrap();
        assert_eq!(model.images_decoded, 1, "solo la base color se decodifica");
        assert_eq!(model.images.len(), 1);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn log_captured_negative_scale_one_warn_with_node() {
        let gltf = r#"{"asset":{"version":"2.0"},
            "buffers":[{"uri":"DATA","byteLength":36}],
            "bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":36,"target":34962}],
            "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,1]}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
            "nodes":[{"name":"padre","mesh":0,"scale":[-1,1,1]}],"scenes":[{"nodes":[0]}],"scene":0}"#;
        let mut bin = Vec::new();
        for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for v in p {
                bin.extend_from_slice(&v.to_le_bytes());
            }
        }
        let gltf = gltf.replace("DATA", &data_uri(&bin));
        let path = temp_file("neglog", gltf.as_bytes());

        let (_, events) = captured_warns(|| load_gltf(&path).unwrap());
        assert_eq!(events.len(), 1, "exactamente 1 WARN: {events:?}");
        assert!(
            events[0].contains("padre"),
            "el WARN debe incluir el nodo: {}",
            events[0]
        );
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn nonexistent_path_errors() {
        let path = std::env::temp_dir().join("no_existe_123.gltf");
        assert!(matches!(load_gltf(&path), Err(AssetError::Io(_))));
    }

    #[test]
    fn texture_size_limit() {
        // 8192 aceptado; 8193 rechazado (límite 8192 px/lado).
        assert!(validate_texture_size(8192, 8192).is_ok());
        assert!(matches!(
            validate_texture_size(8193, 1),
            Err(AssetError::TextureTooLarge { .. })
        ));
    }

    #[test]
    fn non_triangle_mode_is_skipped() {
        // Malla con 2 primitivas: una LINES (mode 1) y una de triángulos.
        // La de líneas se omite; la de triángulos carga.
        let gltf = r#"{"asset":{"version":"2.0"},
            "buffers":[{"uri":"DATA","byteLength":36}],
            "bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":36,"target":34962}],
            "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,1]}],
            "meshes":[{"primitives":[
              {"attributes":{"POSITION":0},"mode":1},
              {"attributes":{"POSITION":0}}
            ]}],
            "nodes":[{"mesh":0}],"scenes":[{"nodes":[0]}],"scene":0}"#;
        let mut bin = Vec::new();
        for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for v in p {
                bin.extend_from_slice(&v.to_le_bytes());
            }
        }
        let gltf = gltf.replace("DATA", &data_uri(&bin));
        let path = temp_file("lines", gltf.as_bytes());
        let model = load_gltf(&path).unwrap();
        assert_eq!(
            model.primitives.len(),
            1,
            "la primitiva LINES debe omitirse"
        );
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn negative_determinant_scale_loads() {
        // Nodo con escala de determinante negativo: carga (con aviso en el log).
        let gltf = r#"{"asset":{"version":"2.0"},
            "buffers":[{"uri":"DATA","byteLength":36}],
            "bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":36,"target":34962}],
            "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,1]}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
            "nodes":[{"mesh":0,"scale":[-1,1,1]}],"scenes":[{"nodes":[0]}],"scene":0}"#;
        let mut bin = Vec::new();
        for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for v in p {
                bin.extend_from_slice(&v.to_le_bytes());
            }
        }
        let gltf = gltf.replace("DATA", &data_uri(&bin));
        let path = temp_file("negscale", gltf.as_bytes());
        let model = load_gltf(&path).unwrap();
        assert_eq!(model.primitives.len(), 1);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn root_scale_applies_to_aabb() {
        // Nodo raíz con escala 2 sobre un quad de tamaño 1 → AABB ±1.
        let gltf = r#"{"asset":{"version":"2.0"},
            "buffers":[{"uri":"DATA","byteLength":48}],
            "bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":48,"target":34962}],
            "accessors":[{"bufferView":0,"componentType":5126,"count":4,"type":"VEC3","min":[-0.5,-0.5,0],"max":[0.5,0.5,0]}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
            "nodes":[{"mesh":0,"scale":[2,2,2]}],"scenes":[{"nodes":[0]}],"scene":0}"#;
        let mut bin = Vec::new();
        for p in [
            [-0.5f32, -0.5, 0.0],
            [0.5, -0.5, 0.0],
            [0.5, 0.5, 0.0],
            [-0.5, 0.5, 0.0],
        ] {
            for v in p {
                bin.extend_from_slice(&v.to_le_bytes());
            }
        }
        let gltf = gltf.replace("DATA", &data_uri(&bin));
        let path = temp_file("rootscale", gltf.as_bytes());
        let model = load_gltf(&path).unwrap();
        assert!(
            (model.aabb.0.x + 1.0).abs() < 1e-4,
            "aabb.min.x={}",
            model.aabb.0.x
        );
        assert!(
            (model.aabb.1.x - 1.0).abs() < 1e-4,
            "aabb.max.x={}",
            model.aabb.1.x
        );
        assert!(
            (model.aabb.1.y - 1.0).abs() < 1e-4,
            "aabb.max.y={}",
            model.aabb.1.y
        );
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn ignored_features_load_with_single_summary() {
        // Animación + cámara + vertex color: un único aviso resumido (se
        // registra) y el modelo carga. alphaMode BLEND ya se soporta y no
        // debe aparecer en el aviso.
        let gltf = r#"{"asset":{"version":"2.0"},
            "buffers":[{"uri":"DATA","byteLength":36}],
            "bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":36,"target":34962}],
            "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,1]}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0,"COLOR_0":0}}]}],
            "materials":[{"alphaMode":"BLEND"}],
            "cameras":[{"type":"perspective","perspective":{"yfov":1.0,"znear":0.1}}],
            "animations":[{"channels":[],"samplers":[]}],
            "nodes":[{"mesh":0}],"scenes":[{"nodes":[0]}],"scene":0}"#;
        let mut bin = Vec::new();
        for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for v in p {
                bin.extend_from_slice(&v.to_le_bytes());
            }
        }
        let gltf = gltf.replace("DATA", &data_uri(&bin));
        let path = temp_file("ignored", gltf.as_bytes());
        let (model, warns) = captured_warns(|| load_gltf(&path).unwrap());
        assert_eq!(model.primitives.len(), 1);
        assert_eq!(
            model.materials[0].alpha_mode,
            MaterialAlphaMode::Blend,
            "alphaMode BLEND debe parsearse al campo"
        );
        assert_eq!(warns.len(), 1, "exactamente 1 WARN resumido: {warns:?}");
        for feature in ["animación", "cámara", "vertex color"] {
            assert!(
                warns[0].contains(feature),
                "el WARN debe mencionar '{feature}': {}",
                warns[0]
            );
        }
        assert!(
            !warns[0].contains("alphaMode"),
            "alphaMode ya no se ignora: {}",
            warns[0]
        );
        let _ = fs::remove_file(&path);
    }

    /// glTF mínimo de un triángulo con un material asignado a la primitiva.
    fn tri_gltf_with_materials(materials: &str) -> String {
        let mut bin = Vec::new();
        for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for v in p {
                bin.extend_from_slice(&v.to_le_bytes());
            }
        }
        for i in [0u16, 1, 2] {
            bin.extend_from_slice(&i.to_le_bytes());
        }
        let uri = data_uri(&bin);
        format!(
            r#"{{"asset":{{"version":"2.0"}},
            "buffers":[{{"uri":"{uri}","byteLength":{}}}],
            "bufferViews":[
              {{"buffer":0,"byteOffset":0,"byteLength":36,"target":34962}},
              {{"buffer":0,"byteOffset":36,"byteLength":6,"target":34963}}
            ],
            "accessors":[
              {{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,1]}},
              {{"bufferView":1,"componentType":5123,"count":3,"type":"SCALAR"}}
            ],
            "materials":{materials},
            "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"indices":1,"material":0}}]}}],
            "nodes":[{{"mesh":0}}],"scenes":[{{"nodes":[0]}}],"scene":0}}"#,
            bin.len()
        )
    }

    #[test]
    fn material_alpha_mode_opaque_by_default() {
        let gltf = tri_gltf_with_materials(r#"[{"pbrMetallicRoughness":{}}]"#);
        let path = temp_file("alpha_opaque", gltf.as_bytes());
        let model = load_gltf(&path).unwrap();
        assert_eq!(model.materials.len(), 1);
        assert_eq!(model.materials[0].alpha_mode, MaterialAlphaMode::Opaque);
        assert_eq!(model.materials[0].alpha_cutoff, 0.5);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn material_alpha_mode_mask_default_cutoff() {
        let gltf = tri_gltf_with_materials(r#"[{"alphaMode":"MASK"}]"#);
        let path = temp_file("alpha_mask_default", gltf.as_bytes());
        let model = load_gltf(&path).unwrap();
        assert_eq!(model.materials.len(), 1);
        assert_eq!(model.materials[0].alpha_mode, MaterialAlphaMode::Mask);
        assert_eq!(model.materials[0].alpha_cutoff, 0.5);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn material_alpha_mode_mask_explicit_cutoff() {
        let gltf = tri_gltf_with_materials(r#"[{"alphaMode":"MASK","alphaCutoff":0.25}]"#);
        let path = temp_file("alpha_mask_cutoff", gltf.as_bytes());
        let model = load_gltf(&path).unwrap();
        assert_eq!(model.materials.len(), 1);
        assert_eq!(model.materials[0].alpha_mode, MaterialAlphaMode::Mask);
        assert_eq!(model.materials[0].alpha_cutoff, 0.25);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn material_alpha_mode_blend() {
        let gltf = tri_gltf_with_materials(r#"[{"alphaMode":"BLEND"}]"#);
        let path = temp_file("alpha_blend", gltf.as_bytes());
        let model = load_gltf(&path).unwrap();
        assert_eq!(model.materials.len(), 1);
        assert_eq!(model.materials[0].alpha_mode, MaterialAlphaMode::Blend);
        let _ = fs::remove_file(&path);
    }
}

#[cfg(test)]
mod cache_tests {
    use super::*;
    use std::fs;
    use std::io::Cursor;

    fn temp_file(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let mut path = std::env::temp_dir();
        path.push(format!("gn_asset_{name}_{}.gltf", std::process::id()));
        fs::write(&path, bytes).unwrap();
        path
    }

    fn data_uri(bytes: &[u8]) -> String {
        use base64::Engine;
        let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
        format!("data:application/octet-stream;base64,{b64}")
    }

    #[test]
    #[allow(clippy::useless_format)]
    fn image_cache_reuses_decoded_image_by_content() {
        let mut png = Cursor::new(Vec::new());
        image::ImageBuffer::<image::Rgba<u8>, _>::from_pixel(1, 1, image::Rgba([10, 20, 30, 255]))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let png = png.into_inner();
        let gltf = format!(
            r#"{{"asset":{{"version":"2.0"}},
            "buffers":[{{"uri":"BIN","byteLength":36}}],
            "bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":36,"target":34962}}],
            "accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,1]}}],
            "images":[{{"uri":"IMG"}}],
            "textures":[{{"source":0}}],
            "materials":[{{"pbrMetallicRoughness":{{"baseColorTexture":{{"index":0}}}}}}],
            "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"material":0}}]}}],
            "nodes":[{{"mesh":0}}],"scenes":[{{"nodes":[0]}}],"scene":0}}"#
        );
        let mut bin = Vec::new();
        for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for v in p {
                bin.extend_from_slice(&v.to_le_bytes());
            }
        }
        let gltf = gltf
            .replace("BIN", &data_uri(&bin))
            .replace("IMG", &data_uri(&png));
        let path = temp_file("cache", gltf.as_bytes());
        let mut cache = ImageCache::new(2);
        let first = load_gltf_cached(&path, &mut cache).unwrap();
        assert_eq!(cache.stats().total_inserted, 1);
        let second = load_gltf_cached(&path, &mut cache).unwrap();
        assert_eq!(
            cache.stats().total_inserted,
            1,
            "no debe decodificar de nuevo"
        );
        assert!(
            cache.stats().reused + cache.stats().revived >= 1,
            "debe contar un hit de caché"
        );
        assert_eq!(first.images[0].pixels, second.images[0].pixels);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn compress_image_detects_opaque_vs_transparent() {
        // Imagen 64x64 opaca.
        let mut opaque = vec![0u8; 64 * 64 * 4];
        for pixel in opaque.chunks_exact_mut(4) {
            pixel[0] = 10;
            pixel[1] = 20;
            pixel[2] = 30;
            pixel[3] = 255;
        }
        let compressed = compress_image(&opaque, 64, 64).expect("comprime");
        assert_eq!(compressed.format, CompressedTextureFormat::Bc1Srgb);
        assert_eq!(
            compressed.mips[0].data.len(),
            texpresso::Format::Bc1.compressed_size(64, 64)
        );

        // Imagen 64x64 con transparencia.
        let mut transparent = opaque.clone();
        transparent[3] = 128;
        let compressed_t = compress_image(&transparent, 64, 64).expect("comprime");
        assert_eq!(compressed_t.format, CompressedTextureFormat::Bc3Srgb);
        assert_eq!(
            compressed_t.mips[0].data.len(),
            texpresso::Format::Bc3.compressed_size(64, 64)
        );

        // Imagen pequeña no se comprime.
        let small = vec![0u8; 16 * 16 * 4];
        assert!(compress_image(&small, 16, 16).is_none());
    }

    #[test]
    fn ztex_roundtrips() {
        let mut rgba = vec![0u8; 64 * 64 * 4];
        for (i, byte) in rgba.iter_mut().enumerate() {
            *byte = (i % 256) as u8;
        }
        // forzar opacidad completa
        for pixel in rgba.chunks_exact_mut(4) {
            pixel[3] = 255;
        }
        let compressed = compress_image(&rgba, 64, 64).expect("comprime");
        let bytes = ztex_to_bytes(&compressed);
        let decoded = ztex_from_bytes(&bytes).expect("deserializa");
        assert_eq!(decoded, compressed);
        assert_eq!(decoded.width, 64);
        assert_eq!(decoded.height, 64);
        assert_eq!(decoded.format, CompressedTextureFormat::Bc1Srgb);
    }

    #[test]
    fn hierarchical_primitives_keep_local_geometry_with_world_piece() {
        // Nodo raíz con escala 2: la geometría queda en espacio local del nodo
        // (sin hornear) y la pieza lleva la matriz/TRS global; el AABB sí es
        // de mundo.
        let gltf = r#"{"asset":{"version":"2.0"},
            "buffers":[{"uri":"DATA","byteLength":36}],
            "bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":36,"target":34962}],
            "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,1]}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
            "nodes":[{"name":"tri","mesh":0,"scale":[2,2,2]}],"scenes":[{"nodes":[0]}],"scene":0}"#;
        let mut bin = Vec::new();
        for p in [[1.0f32, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] {
            for v in p {
                bin.extend_from_slice(&v.to_le_bytes());
            }
        }
        let gltf = gltf.replace("DATA", &data_uri(&bin));
        let path = temp_file("localgeo", gltf.as_bytes());
        let model = load_gltf(&path).unwrap();
        assert_eq!(model.primitives.len(), 1);
        // Las posiciones locales no se escalan (no se hornean dos veces).
        for (i, p) in model.primitives[0].positions.iter().enumerate() {
            let expected = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]][i];
            assert!(
                (Vec3::from(*p) - Vec3::from(expected)).length() < 1e-4,
                "posición local alterada: {p:?}"
            );
        }
        assert_eq!(model.pieces.len(), 1);
        let piece = &model.pieces[0];
        assert_eq!(piece.name, "tri");
        assert_eq!(piece.primitive, 0);
        assert_eq!(piece.world_scale, [2.0, 2.0, 2.0]);
        let world = Mat4::from_cols_array(&piece.world_matrix);
        let transformed = world.transform_point3(Vec3::new(1.0, 0.0, 0.0));
        assert!(
            (transformed - Vec3::new(2.0, 0.0, 0.0)).length() < 1e-4,
            "mundo={transformed:?}"
        );
        // El AABB sigue en mundo.
        assert!((model.aabb.1.x - 2.0).abs() < 1e-4, "aabb={:?}", model.aabb);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn multi_node_gltf_splits_names_transforms_materials_and_textures() {
        // Raíz en (10,0,0) con dos hijas: "glass" (escala 2, traslación local
        // (0,1,0), material 0 BLEND con imagen roja) y un nodo sin nombre
        // (traslación local (3,0,0), material 1 con imagen azul).
        use std::io::Cursor;
        let mk_png = |rgb: [u8; 3]| -> String {
            let img =
                image::RgbaImage::from_pixel(1, 1, image::Rgba([rgb[0], rgb[1], rgb[2], 255]));
            let mut b = Cursor::new(Vec::new());
            image::DynamicImage::ImageRgba8(img)
                .write_to(&mut b, image::ImageFormat::Png)
                .unwrap();
            data_uri(&b.into_inner())
        };
        let img0 = mk_png([255, 0, 0]);
        let img1 = mk_png([0, 0, 255]);
        let mut bin = Vec::new();
        for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for v in p {
                bin.extend_from_slice(&v.to_le_bytes());
            }
        }
        let buf = data_uri(&bin);
        let gltf = format!(
            r#"{{"asset":{{"version":"2.0"}},
            "buffers":[{{"uri":"{buf}","byteLength":36}}],
            "bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":36,"target":34962}}],
            "accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,1]}}],
            "images":[{{"uri":"{img0}"}},{{"uri":"{img1}"}}],
            "textures":[{{"source":0}},{{"source":1}}],
            "materials":[
              {{"alphaMode":"BLEND","pbrMetallicRoughness":{{"baseColorFactor":[0.3,0.3,0.3,0.35],"baseColorTexture":{{"index":0}}}}}},
              {{"pbrMetallicRoughness":{{"baseColorFactor":[0.0,0.5,1.0,1.0],"baseColorTexture":{{"index":1}}}}}}
            ],
            "meshes":[
              {{"primitives":[{{"attributes":{{"POSITION":0}},"material":0}}]}},
              {{"primitives":[{{"attributes":{{"POSITION":0}},"material":1}}]}}
            ],
            "nodes":[
              {{"name":"root","translation":[10,0,0],"children":[1,2]}},
              {{"name":"glass","mesh":0,"translation":[0,1,0],"scale":[2,2,2]}},
              {{"mesh":1,"translation":[3,0,0]}}
            ],
            "scenes":[{{"nodes":[0]}}],"scene":0}}"#
        );
        let mut cache = ImageCache::new(2);
        let model =
            load_gltf_from_bytes_named(gltf.as_bytes(), &mut cache, None, "car_scene").unwrap();
        assert_eq!(model.images.len(), 2);
        assert_eq!(model.materials.len(), 2);
        assert_eq!(model.materials[0].alpha_mode, MaterialAlphaMode::Blend);
        assert_eq!(model.materials[1].alpha_mode, MaterialAlphaMode::Opaque);
        assert_eq!(model.materials[0].alpha_cutoff, 0.5);
        assert_eq!(model.pieces.len(), 2, "una pieza por nodo con geometría");

        let glass = &model.pieces[0];
        assert_eq!(glass.name, "glass");
        assert_eq!(glass.translation, [0.0, 1.0, 0.0]);
        assert_eq!(glass.scale, [2.0, 2.0, 2.0]);
        assert_eq!(glass.world_translation, [10.0, 1.0, 0.0]);
        assert_eq!(glass.world_scale, [2.0, 2.0, 2.0]);
        assert_eq!(glass.material, Some(0));
        assert_eq!(glass.texture, Some(0));
        assert_eq!(
            model.piece_texture(glass).unwrap().pixels[0..4],
            [255, 0, 0, 255]
        );
        assert_eq!(
            model.piece_material(glass).unwrap().base_color_factor[3],
            0.35
        );

        let unnamed = &model.pieces[1];
        assert_eq!(unnamed.name, "car_scene_sub_2");
        assert_eq!(unnamed.translation, [3.0, 0.0, 0.0]);
        assert_eq!(unnamed.world_translation, [13.0, 0.0, 0.0]);
        assert_eq!(unnamed.material, Some(1));
        assert_eq!(unnamed.texture, Some(1));
        assert_eq!(
            model.piece_texture(unnamed).unwrap().pixels[0..4],
            [0, 0, 255, 255]
        );
        let world = Mat4::from_cols_array(&unnamed.world_matrix);
        assert!((world.transform_point3(Vec3::ZERO) - Vec3::new(13.0, 0.0, 0.0)).length() < 1e-4);
    }

    #[test]
    fn khr_specular_glossiness_accepted() {
        // Mínimo glTF con extensionsRequired KHR_materials_pbrSpecularGlossiness.
        let mut bin = Vec::new();
        for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for v in p {
                bin.extend_from_slice(&v.to_le_bytes());
            }
        }
        let uri = data_uri(&bin);
        let gltf = format!(
            r#"{{"asset":{{"version":"2.0"}},"extensionsRequired":["KHR_materials_pbrSpecularGlossiness"],
            "buffers":[{{"uri":"{uri}","byteLength":{}}}],
            "bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":36,"target":34962}}],
            "accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,1]}}],
            "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}}}}]}}],
            "nodes":[{{"mesh":0}}],"scenes":[{{"nodes":[0]}}],"scene":0}}"#,
            bin.len()
        );
        let path = temp_file("khr", gltf.as_bytes());
        let model = load_gltf(&path).unwrap();
        assert_eq!(model.primitives.len(), 1);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn khr_specular_glossiness_keeps_faithful_factors() {
        // Mínimo glTF con spec/gloss y factores: el difuso reemplaza el albedo,
        // metálico es 0 y rugosidad = 1 - glossiness, conservando F0 y
        // glossiness sin degradar (D160).
        let mut bin = Vec::new();
        for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for v in p {
                bin.extend_from_slice(&v.to_le_bytes());
            }
        }
        let uri = data_uri(&bin);
        let gltf = format!(
            r#"{{"asset":{{"version":"2.0"}},
            "extensionsRequired":["KHR_materials_pbrSpecularGlossiness"],
            "buffers":[{{"uri":"{uri}","byteLength":{}}}],
            "bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":36,"target":34962}}],
            "accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,1]}}],
            "materials":[{{"name":"spec_gloss",
                "extensions":{{"KHR_materials_pbrSpecularGlossiness":{{
                    "diffuseFactor":[0.8,0.2,0.1,1.0],
                    "specularFactor":[0.9,0.8,0.7],
                    "glossinessFactor":0.75
                }}}},
                "pbrMetallicRoughness":{{
                    "baseColorFactor":[1,1,1,1],
                    "metallicFactor":0.9,
                    "roughnessFactor":0.1
                }}
            }}],
            "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"material":0}}]}}],
            "nodes":[{{"mesh":0}}],"scenes":[{{"nodes":[0]}}],"scene":0}}"#,
            bin.len()
        );
        let path = temp_file("sgfaithful", gltf.as_bytes());
        let model = load_gltf(&path).unwrap();
        let material = &model.materials[0];
        assert_eq!(
            material.base_color_factor,
            [0.8, 0.2, 0.1, 1.0],
            "el difuso reemplaza el albedo"
        );
        assert_eq!(material.metallic_factor, 0.0, "spec/gloss no es metálico");
        assert!(
            (material.roughness_factor - 0.25).abs() < 1e-6,
            "rugosidad = 1 - glossiness"
        );
        assert!(material.spec_gloss, "debe marcarse el modo spec/gloss");
        assert_eq!(material.specular_factor, [0.9, 0.8, 0.7]);
        assert!((material.glossiness_factor - 0.75).abs() < 1e-6);
        assert_eq!(material.specular_glossiness_texture, None);
        assert_eq!(
            material.metallic_roughness_texture, None,
            "el mapa MR no se usa en spec/gloss"
        );
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn khr_specular_glossiness_textures_override_pbr() {
        // Difuso/especular/glossiness con texturas y pbrMetallicRoughness con
        // texturas propias: la extensión reemplaza albedo y el mapa MR (D160).
        const PNG_1X1: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        use base64::Engine;
        let png_uri = format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(PNG_1X1)
        );
        let mut bin = Vec::new();
        for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for v in p {
                bin.extend_from_slice(&v.to_le_bytes());
            }
        }
        let uri = data_uri(&bin);
        let gltf = format!(
            r#"{{"asset":{{"version":"2.0"}},
            "extensionsRequired":["KHR_materials_pbrSpecularGlossiness"],
            "buffers":[{{"uri":"{uri}","byteLength":{}}}],
            "bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":36,"target":34962}}],
            "accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,1]}}],
            "images":[{{"uri":"{png_uri}"}},{{"uri":"{png_uri}"}},{{"uri":"{png_uri}"}}],
            "textures":[{{"source":0}},{{"source":1}},{{"source":2}}],
            "materials":[{{"name":"spec_gloss_texturas",
                "extensions":{{"KHR_materials_pbrSpecularGlossiness":{{
                    "diffuseFactor":[0.8,0.2,0.1,1.0],
                    "diffuseTexture":{{"index":0}},
                    "specularFactor":[0.9,0.8,0.7],
                    "specularGlossinessTexture":{{"index":1}},
                    "glossinessFactor":0.75
                }}}},
                "pbrMetallicRoughness":{{
                    "baseColorFactor":[1,1,1,1],
                    "baseColorTexture":{{"index":2}},
                    "metallicFactor":0.9,
                    "roughnessFactor":0.1,
                    "metallicRoughnessTexture":{{"index":2}}
                }}
            }}],
            "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"material":0}}]}}],
            "nodes":[{{"mesh":0}}],"scenes":[{{"nodes":[0]}}],"scene":0}}"#,
            bin.len()
        );
        let path = temp_file("sgtextures", gltf.as_bytes());
        let model = load_gltf(&path).unwrap();
        let material = &model.materials[0];
        assert_eq!(material.base_color_factor, [0.8, 0.2, 0.1, 1.0]);
        assert_eq!(
            material.base_color_texture,
            Some(0),
            "difuso reemplaza el albedo"
        );
        assert_eq!(material.metallic_roughness_texture, None);
        assert_eq!(material.specular_glossiness_texture, Some(1));
        assert_eq!(material.specular_factor, [0.9, 0.8, 0.7]);
        assert!((material.glossiness_factor - 0.75).abs() < 1e-6);
        assert!(material.spec_gloss);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn sub_meshes_material_index_differentiated() {
        // glTF con 2 primitivas y 2 materiales distintos.
        let positions = [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let mut bin = Vec::new();
        for p in positions {
            bin.extend_from_slice(&p.to_le_bytes());
        }
        let uri = data_uri(&bin);
        let gltf = format!(
            r#"{{"asset":{{"version":"2.0"}},
            "buffers":[{{"uri":"{uri}","byteLength":{}}}],
            "bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":{},"target":34962}}],
            "accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,1]}}],
            "materials":[{{"pbrMetallicRoughness":{{"baseColorFactor":[1,0,0,1]}}}},{{"pbrMetallicRoughness":{{"baseColorFactor":[0,1,0,1]}}}}],
            "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"material":0}},{{"attributes":{{"POSITION":0}},"material":1}}]}}],
            "nodes":[{{"mesh":0}}],"scenes":[{{"nodes":[0]}}],"scene":0}}"#,
            bin.len(),
            bin.len()
        );
        let path = temp_file("submesh", gltf.as_bytes());
        let model = load_gltf(&path).unwrap();
        assert!(
            model.sub_meshes.len() >= 2,
            "sub_meshes={:?}",
            model.sub_meshes
        );
        assert_ne!(
            model.sub_meshes[0].material_index, model.sub_meshes[1].material_index,
            "material_index deben diferir"
        );
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn gltf_metallic_roughness_factors_with_and_without_texture() {
        // PNG 1x1 válido para que la textura MR se decodifique y remapee.
        const PNG_1X1: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        use base64::Engine;
        let png_uri = format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(PNG_1X1)
        );
        let mut bin = Vec::new();
        for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for v in p {
                bin.extend_from_slice(&v.to_le_bytes());
            }
        }
        let uri = data_uri(&bin);
        let gltf = format!(
            r#"{{"asset":{{"version":"2.0"}},
            "buffers":[{{"uri":"{uri}","byteLength":{}}}],
            "bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":36,"target":34962}}],
            "accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,1]}}],
            "images":[{{"uri":"{png_uri}"}}],
            "textures":[{{"source":0}}],
            "materials":[
              {{"name":"sin_factores","pbrMetallicRoughness":{{}}}},
              {{"name":"con_textura_mr","pbrMetallicRoughness":{{"metallicFactor":0.25,"roughnessFactor":0.6,"metallicRoughnessTexture":{{"index":0}}}}}},
              {{"name":"sin_textura_mr","pbrMetallicRoughness":{{"metallicFactor":0.0,"roughnessFactor":0.849}}}}
            ],
            "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"material":1}}]}}],
            "nodes":[{{"mesh":0}}],"scenes":[{{"nodes":[0]}}],"scene":0}}"#,
            bin.len()
        );
        let path = temp_file("mrfactors", gltf.as_bytes());
        let model = load_gltf(&path).unwrap();
        assert_eq!(model.materials.len(), 3);

        let defaults = &model.materials[0];
        assert_eq!(defaults.metallic_factor, 1.0, "glTF sin factor usa 1.0");
        assert_eq!(defaults.roughness_factor, 1.0, "glTF sin factor usa 1.0");
        assert_eq!(defaults.metallic_roughness_texture, None);

        let with_mr = &model.materials[1];
        assert!((with_mr.metallic_factor - 0.25).abs() < 1e-6);
        assert!((with_mr.roughness_factor - 0.6).abs() < 1e-6);
        assert_eq!(
            with_mr.metallic_roughness_texture,
            Some(0),
            "la textura MR debe quedar referenciada"
        );

        let without_mr = &model.materials[2];
        assert_eq!(without_mr.metallic_factor, 0.0);
        assert!((without_mr.roughness_factor - 0.849).abs() < 1e-6);
        assert_eq!(without_mr.metallic_roughness_texture, None);
        let _ = fs::remove_file(&path);
    }
}
