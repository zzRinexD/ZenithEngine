//! Escena de referencia PBR (`--scene pbr`, fase 0b).
//!
//! Bola de materiales determinista para comparar capturas A/B entre fases de
//! iluminación: barrido de rugosidad metálica (0.1 / 0.5 / 0.9), dieléctrico
//! liso y rugoso, panel con mapa de normales procedural, esfera emisiva, una
//! esfera spec/gloss (KHR_materials_pbrSpecularGlossiness) y una cinta de doble
//! cara sobre un suelo neutro. La tabla de materiales, la de objetos, las mallas
//! y las texturas procedurales son funciones puras y testeables sin GPU; el
//! host (`main.rs`) solo sube lo que describen.

use std::collections::HashMap;

use gn_core::store::{Handle, MaterialTag, MeshTag};
use gn_math::{Quat, Vec3};
use gn_rhi::{Vertex, plane_mesh, sphere_mesh};
use gn_scene::{MeshRenderer, Name, Transform, World};

/// Radio de las esferas de la escena (apoyadas en el suelo: centro en y = radio).
pub const SPHERE_RADIUS: f32 = 0.55;
/// Lado de la textura procedural del mapa de normales (potencia de dos).
pub const NORMAL_MAP_SIZE: u32 = 128;
/// Lado de la textura emisiva procedural.
pub const EMISSIVE_TEXTURE_SIZE: u32 = 16;
/// Lado del suelo cuadrado (XZ) en y = 0.
pub const FLOOR_SIZE: f32 = 12.0;
/// Ancho del panel vertical de fondo.
pub const PANEL_WIDTH: f32 = 7.2;
/// Alto del panel vertical de fondo.
pub const PANEL_HEIGHT: f32 = 2.4;
/// Repeticiones horizontales de la UV del panel (3 tiles de 2.4 de ancho).
pub const PANEL_UV_TILES_X: f32 = 3.0;
/// Radio de la cinta de doble cara (cilindro abierto).
pub const RIBBON_RADIUS: f32 = 0.42;
/// Alto de la cinta de doble cara (apoyada en el suelo).
pub const RIBBON_HEIGHT: f32 = 1.4;
/// Semiángulo de la abertura de la cinta en grados: es una cáscara en «C»
/// abierta hacia la cámara. El fondo interior (θ ≈ 180°) muestra la cara
/// trasera, que hoy el culling BACK descarta (hueco visible) y la fase 2 debe
/// rellenar con el soporte double-sided.
pub const RIBBON_GAP_HALF_ANGLE_DEG: f32 = 55.0;
/// Segmentos del arco de la cinta.
pub const RIBBON_SEGMENTS: u32 = 32;
/// Giro alrededor de Y que orienta la abertura de la cinta hacia la cámara.
pub const RIBBON_YAW_RAD: f32 = -0.68;
/// Dirección de propagación de la luz por defecto de la escena de referencia:
/// desciende, avanza hacia -Z (alejándose de la cámara) y hacia +X, así que
/// ilumina la cara +Z del panel, el suelo +Y y los brillos superiores de las
/// esferas. Se puede sobrescribir con `--light-dir`.
pub const REFERENCE_LIGHT_DIR: (f32, f32, f32) = (0.45, -1.0, -0.65);

/// Malla que usa un objeto de la escena de referencia.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PbrMeshKind {
    /// Suelo horizontal [`FLOOR_SIZE`]x[`FLOOR_SIZE`] en y = 0 (UV 1x1).
    Floor,
    /// Panel vertical [`PANEL_WIDTH`]x[`PANEL_HEIGHT`] con UV [`PANEL_UV_TILES_X`]x1.
    Panel,
    /// Esfera de radio [`SPHERE_RADIUS`].
    Sphere,
    /// Cinta vertical de doble cara (cilindro abierto de arco ±140°).
    Ribbon,
}

/// Valores del modelo spec/gloss (KHR_materials_pbrSpecularGlossiness).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpecGlossSpec {
    pub diffuse: [f32; 3],
    pub specular: [f32; 3],
    pub glossiness: f32,
}

/// Descripción de un material de la escena de referencia.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PbrMaterialSpec {
    pub name: &'static str,
    pub base_color: [f32; 4],
    pub metallic: f32,
    pub roughness: f32,
    pub normal_map: bool,
    pub emissive: bool,
    /// Material glTF `doubleSided`: la cinta debe verse por ambas caras.
    /// Hoy el pipeline PBR usa culling BACK; la fase 2 le dará soporte y la
    /// captura A/B mostrará el cambio.
    pub double_sided: bool,
    /// Si está presente, el material se describe en spec/gloss y se sube con
    /// factores especular/glossiness fieles (D160), sin degradar a
    /// metálico/rugosidad.
    pub spec_gloss: Option<SpecGlossSpec>,
}

/// Parámetros que se suben al renderer para un material de la escena.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UploadParams {
    pub color: [f32; 4],
    pub metallic: f32,
    pub roughness: f32,
    /// F0 del material (0.04 para dieléctricos en modo metallic/roughness).
    pub specular_factor: [f32; 3],
    pub glossiness_factor: f32,
    /// true para KHR_materials_pbrSpecularGlossiness.
    pub spec_gloss: bool,
}

impl PbrMaterialSpec {
    /// Parámetros efectivos de subida. En spec/gloss se conservan difuso,
    /// especular y glossiness sin degradar a metálico/rugosidad (D160).
    pub fn upload_parameters(&self) -> UploadParams {
        match self.spec_gloss {
            Some(sg) => UploadParams {
                color: [sg.diffuse[0], sg.diffuse[1], sg.diffuse[2], 1.0],
                metallic: 0.0,
                roughness: (1.0 - sg.glossiness).clamp(0.0, 1.0),
                specular_factor: sg.specular,
                glossiness_factor: sg.glossiness,
                spec_gloss: true,
            },
            None => UploadParams {
                color: self.base_color,
                metallic: self.metallic,
                roughness: self.roughness,
                specular_factor: [0.04; 3],
                glossiness_factor: 1.0,
                spec_gloss: false,
            },
        }
    }
}

/// Descripción de un objeto de la escena de referencia.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PbrObjectSpec {
    pub name: &'static str,
    pub mesh: PbrMeshKind,
    /// Nombre del material en [`material_specs`].
    pub material: &'static str,
    pub translation: [f32; 3],
    /// Rotación alrededor de X en radianes (el panel se tumba 90° para mirar a +Z).
    pub rotation_x: f32,
    /// Rotación alrededor de Y en radianes (la cinta orienta su abertura).
    pub rotation_y: f32,
}

/// Materiales de la escena de referencia, en orden de subida.
pub fn material_specs() -> Vec<PbrMaterialSpec> {
    let plain = |name, base_color, metallic, roughness| PbrMaterialSpec {
        name,
        base_color,
        metallic,
        roughness,
        normal_map: false,
        emissive: false,
        double_sided: false,
        spec_gloss: None,
    };
    vec![
        plain("suelo", [0.42, 0.43, 0.45, 1.0], 0.0, 0.85),
        PbrMaterialSpec {
            normal_map: true,
            ..plain("panel_normal", [0.68, 0.66, 0.62, 1.0], 0.0, 0.55)
        },
        plain("metal_rugosidad_0.1", [0.78, 0.80, 0.84, 1.0], 1.0, 0.10),
        plain("metal_rugosidad_0.5", [0.78, 0.80, 0.84, 1.0], 1.0, 0.50),
        plain("metal_rugosidad_0.9", [0.78, 0.80, 0.84, 1.0], 1.0, 0.90),
        plain("dielectrico_liso", [0.72, 0.10, 0.08, 1.0], 0.0, 0.12),
        plain("dielectrico_rugoso", [0.10, 0.25, 0.62, 1.0], 0.0, 0.85),
        PbrMaterialSpec {
            emissive: true,
            ..plain("emisivo", [0.04, 0.04, 0.04, 1.0], 0.0, 0.50)
        },
        PbrMaterialSpec {
            double_sided: true,
            ..plain("doble_cara", [0.12, 0.55, 0.42, 1.0], 0.0, 0.35)
        },
        PbrMaterialSpec {
            spec_gloss: Some(SpecGlossSpec {
                diffuse: [0.75, 0.25, 0.10],
                specular: [1.0, 0.86, 0.57],
                glossiness: 0.85,
            }),
            // Valores coherentes con la conversión fiel: difuso, metálico 0
            // (F0 especular) y rugosidad 1 - glossiness. El test comprueba
            // que `upload_parameters()` coincide.
            ..plain("spec_gloss", [0.75, 0.25, 0.10, 1.0], 0.0, 0.15)
        },
    ]
}

/// Objetos de la escena de referencia: suelo, panel con normal map, seis
/// esferas centrales (tres metales, dos dieléctricos y la emisiva), una esfera
/// spec/gloss a la izquierda y la cinta de doble cara a la derecha.
pub fn object_specs() -> Vec<PbrObjectSpec> {
    let panel_rotation = std::f32::consts::FRAC_PI_2;
    let mut objects = vec![
        PbrObjectSpec {
            name: "suelo",
            mesh: PbrMeshKind::Floor,
            material: "suelo",
            translation: [0.0, 0.0, 0.0],
            rotation_x: 0.0,
            rotation_y: 0.0,
        },
        PbrObjectSpec {
            name: "panel_normal",
            mesh: PbrMeshKind::Panel,
            material: "panel_normal",
            translation: [0.0, 1.2, -0.85],
            rotation_x: panel_rotation,
            rotation_y: 0.0,
        },
    ];
    let spheres: [(&str, &str, f32); 7] = [
        ("metal_01", "metal_rugosidad_0.1", -3.25),
        ("metal_05", "metal_rugosidad_0.5", -1.95),
        ("metal_09", "metal_rugosidad_0.9", -0.65),
        ("dielectrico_liso", "dielectrico_liso", 0.65),
        ("dielectrico_rugoso", "dielectrico_rugoso", 1.95),
        ("emisivo", "emisivo", 3.25),
        ("spec_gloss", "spec_gloss", -4.45),
    ];
    for (name, material, x) in spheres {
        objects.push(PbrObjectSpec {
            name,
            mesh: PbrMeshKind::Sphere,
            material,
            translation: [x, SPHERE_RADIUS, 0.25],
            rotation_x: 0.0,
            rotation_y: 0.0,
        });
    }
    objects.push(PbrObjectSpec {
        name: "doble_cara",
        mesh: PbrMeshKind::Ribbon,
        material: "doble_cara",
        translation: [4.45, 0.0, 0.25],
        rotation_x: 0.0,
        rotation_y: RIBBON_YAW_RAD,
    });
    objects
}

/// Cámara fija de la escena de referencia: vista ligeramente elevada de frente
/// que encuadra las siete esferas, el panel y la cinta de doble cara.
pub fn reference_camera() -> (Vec3, f32, f32) {
    let position = Vec3::new(0.0, 2.0, 5.8);
    let target = Vec3::new(0.0, 0.9, 0.0);
    let dir = (target - position).normalize();
    (position, dir.x.atan2(-dir.z), dir.y.asin())
}

/// Construye el mundo de la escena de referencia a partir de los handles ya
/// subidos. `materials` debe estar alineado con [`material_specs`].
pub fn build_reference_world(
    floor: &Handle<MeshTag>,
    panel: &Handle<MeshTag>,
    sphere: &Handle<MeshTag>,
    ribbon: &Handle<MeshTag>,
    materials: &[Handle<MaterialTag>],
) -> World {
    let specs = material_specs();
    let mut material_by_name: HashMap<&'static str, Handle<MaterialTag>> = HashMap::new();
    for (spec, handle) in specs.iter().zip(materials.iter()) {
        material_by_name.insert(spec.name, handle.clone());
    }
    let mut world = World::new();
    for spec in object_specs() {
        let Some(material) = material_by_name.get(spec.material).cloned() else {
            continue;
        };
        let mesh = match spec.mesh {
            PbrMeshKind::Floor => floor,
            PbrMeshKind::Panel => panel,
            PbrMeshKind::Sphere => sphere,
            PbrMeshKind::Ribbon => ribbon,
        };
        let entity = world.spawn();
        world.insert(entity, Name(spec.name.into())).ok();
        let rotation = Quat::from_rotation_y(spec.rotation_y)
            * if spec.rotation_x == 0.0 {
                Quat::IDENTITY
            } else {
                Quat::from_rotation_x(spec.rotation_x)
            };
        world
            .insert(
                entity,
                Transform {
                    translation: Vec3::from_array(spec.translation),
                    rotation,
                    scale: Vec3::ONE,
                },
            )
            .ok();
        world
            .insert(
                entity,
                MeshRenderer {
                    mesh: mesh.clone(),
                    material,
                },
            )
            .ok();
    }
    world.propagate();
    world
}

/// Malla en CPU lista para `Renderer::upload_mesh`.
#[derive(Debug, Clone, PartialEq)]
pub struct MeshData {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
}

fn mesh_from_vertices(vertices: &[Vertex], indices: Vec<u32>) -> MeshData {
    MeshData {
        positions: vertices.iter().map(|v| v.position).collect(),
        normals: vertices.iter().map(|v| v.normal).collect(),
        uvs: vertices.iter().map(|v| v.uv).collect(),
        indices,
    }
}

/// Suelo horizontal [`FLOOR_SIZE`]x[`FLOOR_SIZE`] en y = 0, normal +Y.
pub fn floor_mesh() -> Option<MeshData> {
    let (vertices, indices) = plane_mesh(FLOOR_SIZE, FLOOR_SIZE, 1.0, 1.0)?;
    Some(mesh_from_vertices(
        &vertices,
        indices.into_iter().map(u32::from).collect(),
    ))
}

/// Panel horizontal con normal +Y y UV [`PANEL_UV_TILES_X`]x1; el objeto lo
/// rota 90° alrededor de X para quedar vertical mirando a +Z.
pub fn panel_mesh() -> Option<MeshData> {
    let (vertices, indices) = plane_mesh(PANEL_WIDTH, PANEL_HEIGHT, PANEL_UV_TILES_X, 1.0)?;
    Some(mesh_from_vertices(
        &vertices,
        indices.into_iter().map(u32::from).collect(),
    ))
}

/// Esfera de radio [`SPHERE_RADIUS`] con normales suaves.
pub fn sphere_mesh_data() -> Option<MeshData> {
    let (vertices, indices) = sphere_mesh(SPHERE_RADIUS, 32, 16)?;
    Some(mesh_from_vertices(&vertices, indices))
}

/// Cinta vertical de doble cara: cáscara cilíndrica en «C» de radio
/// [`RIBBON_RADIUS`] apoyada en y = 0, con la abertura de
/// [`RIBBON_GAP_HALF_ANGLE_DEG`] hacia +Z local. El fondo interior (θ ≈ 180°)
/// mira hacia -Z local (cara trasera), que hoy el culling descarta y el
/// soporte double-sided de la fase 2 debe dibujar.
pub fn ribbon_mesh() -> MeshData {
    let gap = RIBBON_GAP_HALF_ANGLE_DEG.to_radians();
    let arc = std::f32::consts::TAU - 2.0 * gap;
    let cols = RIBBON_SEGMENTS + 1;
    let mut vertices = Vec::with_capacity(cols as usize * 2);
    for j in 0..cols {
        let t = j as f32 / RIBBON_SEGMENTS as f32;
        let theta = gap + arc * t;
        let (sin_theta, cos_theta) = theta.sin_cos();
        let x = RIBBON_RADIUS * sin_theta;
        let z = RIBBON_RADIUS * cos_theta;
        for row in 0..2 {
            let y = if row == 0 { 0.0 } else { RIBBON_HEIGHT };
            vertices.push(Vertex {
                position: [x, y, z],
                normal: [sin_theta, 0.0, cos_theta],
                uv: [t, row as f32],
            });
        }
    }
    let mut indices = Vec::with_capacity(RIBBON_SEGMENTS as usize * 6);
    for j in 0..RIBBON_SEGMENTS {
        let bottom = j * 2;
        let top = bottom + 1;
        let next_bottom = bottom + 2;
        let next_top = bottom + 3;
        indices.extend_from_slice(&[bottom, next_bottom, next_top, bottom, next_top, top]);
    }
    mesh_from_vertices(&vertices, indices)
}

/// Altura del patrón de bultos del mapa de normales: 4x4 bultos por tile,
/// continuo y repetible con UV enteros.
fn bump_height(u: f32, v: f32) -> f32 {
    let a = (std::f32::consts::PI * 4.0 * u).sin();
    let b = (std::f32::consts::PI * 4.0 * v).sin();
    a * a * b * b
}

fn encode_normal_component(value: f32) -> u8 {
    ((value * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Mapa de normales procedural RGBA8 (128x128) con bultos cuadrados: las
/// derivadas se calculan por diferencias finitas de [`bump_height`].
pub fn normal_map_pixels() -> Vec<u8> {
    let size = NORMAL_MAP_SIZE;
    let eps = 1.0 / size as f32;
    let strength = 6.0;
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        let v = (y as f32 + 0.5) / size as f32;
        for x in 0..size {
            let u = (x as f32 + 0.5) / size as f32;
            let dh_du = (bump_height(u + eps, v) - bump_height(u - eps, v)) / (2.0 * eps);
            let dh_dv = (bump_height(u, v + eps) - bump_height(u, v - eps)) / (2.0 * eps);
            let normal = Vec3::new(-dh_du * strength, -dh_dv * strength, 1.0).normalize();
            out.push(encode_normal_component(normal.x));
            out.push(encode_normal_component(normal.y));
            out.push(encode_normal_component(normal.z));
            out.push(255);
        }
    }
    out
}

/// Textura emisiva procedural RGBA8 (16x16): naranja cálido uniforme.
pub fn emissive_pixels() -> Vec<u8> {
    let size = EMISSIVE_TEXTURE_SIZE;
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for _ in 0..size * size {
        out.extend_from_slice(&[255, 150, 40, 255]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use gn_core::Camera;
    use gn_math::Vec4;

    fn material_by_name(name: &str) -> PbrMaterialSpec {
        material_specs()
            .into_iter()
            .find(|m| m.name == name)
            .unwrap_or_else(|| panic!("material {name} en la tabla"))
    }

    #[test]
    fn material_specs_cover_reference_requirements() {
        let metals: Vec<f32> = [
            "metal_rugosidad_0.1",
            "metal_rugosidad_0.5",
            "metal_rugosidad_0.9",
        ]
        .iter()
        .map(|name| {
            let m = material_by_name(name);
            assert_eq!(m.metallic, 1.0, "{name} debe ser metálico");
            m.roughness
        })
        .collect();
        assert_eq!(metals, vec![0.10, 0.50, 0.90]);

        let smooth = material_by_name("dielectrico_liso");
        let rough = material_by_name("dielectrico_rugoso");
        assert_eq!(smooth.metallic, 0.0);
        assert_eq!(rough.metallic, 0.0);
        assert!(smooth.roughness < 0.2 && rough.roughness > 0.8);

        let panel = material_by_name("panel_normal");
        assert!(panel.normal_map);
        assert!(!panel.emissive);
        let emissive = material_by_name("emisivo");
        assert!(emissive.emissive);
        assert!(!emissive.normal_map);
        assert!(!material_by_name("suelo").normal_map);

        let double_sided = material_by_name("doble_cara");
        assert!(double_sided.double_sided);
        assert!(double_sided.spec_gloss.is_none());

        let spec_gloss = material_by_name("spec_gloss");
        let sg = spec_gloss.spec_gloss.expect("material spec/gloss");
        assert!(!spec_gloss.double_sided);
        assert!(sg.glossiness > 0.8 && sg.specular[0] > 0.9);
        let params = spec_gloss.upload_parameters();
        assert_eq!(
            params.color,
            [sg.diffuse[0], sg.diffuse[1], sg.diffuse[2], 1.0]
        );
        assert_eq!(params.metallic, 0.0, "spec/gloss no es metálico");
        assert!((params.roughness - (1.0 - sg.glossiness)).abs() < 1e-6);
        assert_eq!(params.specular_factor, sg.specular);
        assert_eq!(params.glossiness_factor, sg.glossiness);
        assert!(params.spec_gloss);
    }

    #[test]
    fn object_specs_are_consistent_and_rest_on_floor() {
        let names: Vec<&str> = material_specs().iter().map(|m| m.name).collect();
        let objects = object_specs();
        assert_eq!(objects.len(), 10);
        let mut spheres = 0;
        let mut ribbons = 0;
        for object in &objects {
            assert!(
                names.contains(&object.material),
                "{} referencia un material inexistente: {}",
                object.name,
                object.material
            );
            match object.mesh {
                PbrMeshKind::Sphere => {
                    spheres += 1;
                    assert_eq!(
                        object.translation[1], SPHERE_RADIUS,
                        "{} debe apoyarse en el suelo",
                        object.name
                    );
                }
                PbrMeshKind::Ribbon => {
                    ribbons += 1;
                    assert_eq!(
                        object.translation[1], 0.0,
                        "{} se apoya en y=0",
                        object.name
                    );
                }
                PbrMeshKind::Floor | PbrMeshKind::Panel => {}
            }
        }
        assert_eq!(spheres, 7);
        assert_eq!(ribbons, 1);
        let panel = objects
            .iter()
            .find(|o| o.mesh == PbrMeshKind::Panel)
            .expect("panel");
        assert!((panel.rotation_x - std::f32::consts::FRAC_PI_2).abs() < 1e-6);
        let double_sided = objects
            .iter()
            .find(|o| o.mesh == PbrMeshKind::Ribbon)
            .expect("cinta");
        assert_eq!(material_by_name(double_sided.material).double_sided, true);
        // La abertura de la cinta mira hacia la cámara (eje +Z local girado).
        let (camera_pos, _, _) = reference_camera();
        let base = Vec3::from_array(double_sided.translation);
        let to_camera = Vec3::new(camera_pos.x - base.x, 0.0, camera_pos.z - base.z).normalize();
        let opening = Quat::from_rotation_y(double_sided.rotation_y) * Vec3::Z;
        assert!(
            opening.dot(to_camera) > 0.98,
            "la abertura debe encarar a la cámara: dot={:.3}",
            opening.dot(to_camera)
        );
        let spec_gloss_object = objects
            .iter()
            .find(|o| o.material == "spec_gloss")
            .expect("objeto spec/gloss");
        assert_eq!(spec_gloss_object.mesh, PbrMeshKind::Sphere);
    }

    #[test]
    fn reference_camera_frames_spheres_panel_and_ribbon() {
        let (position, yaw, pitch) = reference_camera();
        assert!(position.is_finite() && yaw.is_finite() && pitch.is_finite());
        let camera = Camera::new(position, yaw, pitch);
        let view = camera.view();
        let proj = gn_core::reverse_z_perspective(1.2, 1.5, 0.1);
        let vp = proj * view;
        let project = |p: Vec3| -> (f32, f32) {
            let clip = vp * Vec4::new(p.x, p.y, p.z, 1.0);
            let ndc = clip.truncate() / clip.w;
            (ndc.x, ndc.y)
        };
        for object in object_specs() {
            if object.mesh != PbrMeshKind::Sphere {
                continue;
            }
            let center = Vec3::from_array(object.translation);
            for offset in [Vec3::ZERO, Vec3::Y * SPHERE_RADIUS, Vec3::X * SPHERE_RADIUS] {
                let (x, y) = project(center + offset);
                assert!(
                    x.abs() < 0.98 && y.abs() < 0.98,
                    "{} fuera de cuadro: ndc=({x:.3},{y:.3})",
                    object.name
                );
            }
        }
        // El panel (7.2x2.4 centrado en y=1.2, z=-0.85) entra completo.
        for x in [-3.6f32, 3.6] {
            for y in [0.0f32, 2.4] {
                let (nx, ny) = project(Vec3::new(x, y, -0.85));
                assert!(
                    nx.abs() < 0.98 && ny.abs() < 0.98,
                    "panel fuera de cuadro en ({x},{y}): ndc=({nx:.3},{ny:.3})"
                );
            }
        }
        // La cinta de doble cara (cáscara en C, 0.42 de radio, 1.4 de alto).
        let ribbon = object_specs()
            .into_iter()
            .find(|o| o.mesh == PbrMeshKind::Ribbon)
            .expect("cinta");
        let base = Vec3::from_array(ribbon.translation);
        for dx in [-RIBBON_RADIUS, RIBBON_RADIUS] {
            for dz in [-RIBBON_RADIUS, RIBBON_RADIUS] {
                for y in [0.0f32, RIBBON_HEIGHT] {
                    let (nx, ny) = project(base + Vec3::new(dx, y, dz));
                    assert!(
                        nx.abs() < 0.98 && ny.abs() < 0.98,
                        "cinta fuera de cuadro en ({dx},{y},{dz}): ndc=({nx:.3},{ny:.3})"
                    );
                }
            }
        }
    }

    #[test]
    fn meshes_are_well_formed() {
        let floor = floor_mesh().expect("suelo");
        assert_eq!(floor.positions.len(), 4);
        assert_eq!(floor.indices.len(), 6);
        assert!(floor.normals.iter().all(|n| *n == [0.0, 1.0, 0.0]));
        let extent = floor
            .positions
            .iter()
            .map(|p| p[0].abs().max(p[2].abs()))
            .fold(0.0f32, f32::max);
        assert!((extent - FLOOR_SIZE * 0.5).abs() < 1e-5);

        let panel = panel_mesh().expect("panel");
        assert_eq!(panel.positions.len(), 4);
        let max_u = panel.uvs.iter().map(|uv| uv[0]).fold(0.0f32, f32::max);
        assert!((max_u - PANEL_UV_TILES_X).abs() < 1e-5);
        let max_z = panel
            .positions
            .iter()
            .map(|p| p[2].abs())
            .fold(0.0f32, f32::max);
        assert!((max_z - PANEL_HEIGHT * 0.5).abs() < 1e-5);

        let sphere = sphere_mesh_data().expect("esfera");
        assert!(sphere.indices.len() % 3 == 0);
        for (position, normal) in sphere.positions.iter().zip(sphere.normals.iter()) {
            let radius =
                (position[0] * position[0] + position[1] * position[1] + position[2] * position[2])
                    .sqrt();
            assert!((radius - SPHERE_RADIUS).abs() < 1e-4, "radio={radius}");
            let len =
                (normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2]).sqrt();
            assert!((len - 1.0).abs() < 1e-4);
        }

        let ribbon = ribbon_mesh();
        assert_eq!(ribbon.positions.len(), (RIBBON_SEGMENTS as usize + 1) * 2);
        assert_eq!(ribbon.indices.len(), RIBBON_SEGMENTS as usize * 6);
        let front = ribbon.normals.iter().filter(|n| n[2] > 0.25).count();
        let back = ribbon.normals.iter().filter(|n| n[2] < -0.25).count();
        assert!(
            front > 0,
            "la cinta debe tener bordes con cara delantera (+Z)"
        );
        assert!(
            back > 0,
            "el fondo interior de la cinta muestra la cara trasera (-Z)"
        );
        let max_y = ribbon.positions.iter().map(|p| p[1]).fold(0.0f32, f32::max);
        assert!((max_y - RIBBON_HEIGHT).abs() < 1e-5);
    }

    #[test]
    fn normal_map_is_unit_and_not_flat() {
        let pixels = normal_map_pixels();
        assert_eq!(
            pixels.len(),
            (NORMAL_MAP_SIZE * NORMAL_MAP_SIZE * 4) as usize
        );
        let mut deviating = 0usize;
        for texel in pixels.chunks_exact(4) {
            assert_eq!(texel[3], 255, "alfa opaco");
            let nx = texel[0] as f32 / 255.0 * 2.0 - 1.0;
            let ny = texel[1] as f32 / 255.0 * 2.0 - 1.0;
            let nz = texel[2] as f32 / 255.0 * 2.0 - 1.0;
            let length = (nx * nx + ny * ny + nz * nz).sqrt();
            assert!(
                (length - 1.0).abs() < 0.05,
                "normal no unitaria: ({nx:.3},{ny:.3},{nz:.3}) len={length:.3}"
            );
            assert!(nz > 0.0, "la normal debe apuntar hacia fuera del plano");
            if (texel[0] as i32 - 128).abs() > 12 || (texel[1] as i32 - 128).abs() > 12 {
                deviating += 1;
            }
        }
        assert!(
            deviating > 500,
            "el mapa de normales debe tener relieve visible ({deviating} texels)"
        );
    }

    #[test]
    fn emissive_texture_is_warm_and_bright() {
        let pixels = emissive_pixels();
        assert_eq!(
            pixels.len(),
            (EMISSIVE_TEXTURE_SIZE * EMISSIVE_TEXTURE_SIZE * 4) as usize
        );
        for texel in pixels.chunks_exact(4) {
            assert_eq!(texel, [255, 150, 40, 255]);
        }
    }

    #[test]
    fn build_reference_world_has_all_objects_and_materials() {
        let floor: Handle<MeshTag> = Handle::stale(1, 0);
        let panel: Handle<MeshTag> = Handle::stale(2, 0);
        let sphere: Handle<MeshTag> = Handle::stale(3, 0);
        let ribbon: Handle<MeshTag> = Handle::stale(4, 0);
        let materials: Vec<Handle<MaterialTag>> = (0..material_specs().len())
            .map(|i| Handle::stale(10 + i as u32, 0))
            .collect();
        let world = build_reference_world(&floor, &panel, &sphere, &ribbon, &materials);
        let instances = world.instances();
        assert_eq!(instances.len(), object_specs().len());
        let mut floor_count = 0;
        let mut panel_count = 0;
        let mut sphere_count = 0;
        let mut ribbon_count = 0;
        for (_model, mesh, material) in &instances {
            if *mesh == floor {
                floor_count += 1;
            } else if *mesh == panel {
                panel_count += 1;
            } else if *mesh == sphere {
                sphere_count += 1;
            } else if *mesh == ribbon {
                ribbon_count += 1;
            }
            assert!(
                materials.contains(material),
                "todos los materiales salen de la tabla"
            );
        }
        assert_eq!(
            (floor_count, panel_count, sphere_count, ribbon_count),
            (1, 1, 7, 1)
        );
    }
}
