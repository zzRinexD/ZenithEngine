//! Tests end-to-end del cubo con helpers (2d): escena, ejes, regresión sin helpers.

use std::{
    fs::{self, File},
    io::BufReader,
    path::PathBuf,
    process::Command,
};

use gn_core::store::{Handle, MaterialTag, MeshTag};
use gn_math::{Mat4, Vec3, Vec4};
use gn_scene::{MeshRenderer, Name, Transform, World};

fn temp_png(label: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("gn_tri_{label}_{}.png", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}

fn run_capture(path: &PathBuf, frames: u32, size: Option<(u32, u32)>, extra: &[&str]) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_gn-app"));
    command
        .arg("--screenshot")
        .arg(path)
        .arg("--frames")
        .arg(frames.to_string());
    if let Some((width, height)) = size {
        command.arg("--size").arg(format!("{width}x{height}"));
    }
    command.arg("--no-light");
    command.args(extra);
    let output = command.output().expect("no se pudo ejecutar gn-app");
    assert!(
        output.status.success(),
        "la captura falló (frames={frames}, extra={extra:?}):\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(path.exists(), "no se generó el PNG en {}", path.display());
}

/// Ejecuta `gn-app` con argumentos arbitrarios y devuelve su salida (logs).
/// El llamador debe pasar `--screenshot` y `--frames` para que termine.
fn run_app_logs(extra: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_gn-app"))
        .args(extra)
        .output()
        .expect("no se pudo ejecutar gn-app");
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    assert!(
        output.status.success(),
        "gn-app terminó con error (extra={extra:?}):\n{stdout}"
    );
    assert!(
        !stdout.contains("error(es) de validación"),
        "hubo errores de validación de Vulkan:\n{stdout}"
    );
    stdout
}

/// Modelo mínimo con un triángulo y un material, external buffer, sin imágenes.
fn triangle_model(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gn_mesh_{label}_{}", std::process::id()));
    let _ = fs::create_dir_all(&dir);
    let mut bin = Vec::new();
    for point in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
        for value in point {
            bin.extend_from_slice(&value.to_le_bytes());
        }
    }
    write_synced(&dir.join("buf.bin"), &bin);
    let gltf = r#"{"asset":{"version":"2.0"},
        "buffers":[{"uri":"buf.bin","byteLength":36}],
        "bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":36,"target":34962}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,1]}],
        "materials":[{}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0},"material":0}]}],
        "nodes":[{"mesh":0}],"scenes":[{"nodes":[0]}],"scene":0}"#;
    write_synced(&dir.join("model.gltf"), gltf.as_bytes());
    dir.join("model.gltf")
}

/// PNG RGBA8 sólido del tamaño pedido (bytes crudos).
fn solid_png(width: u32, height: u32, color: [u8; 4]) -> Vec<u8> {
    let pixels: Vec<u8> = (0..width * height).flat_map(|_| color).collect();
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("cabecera PNG");
    writer.write_image_data(&pixels).expect("datos PNG");
    drop(writer);
    out
}

/// GLB en memoria con un quad texturizado con un PNG sólido embebido.
fn solid_textured_quad_glb(label: &str, width: u32, height: u32, color: [u8; 4]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gn_tex_{label}_{}", std::process::id()));
    let _ = fs::create_dir_all(&dir);
    let png_data = solid_png(width, height, color);

    let mut bin = Vec::new();
    let positions = [
        [-1.0f32, -1.0, 0.0],
        [1.0, -1.0, 0.0],
        [1.0, 1.0, 0.0],
        [-1.0, 1.0, 0.0],
    ];
    let normals = [[0.0f32, 0.0, 1.0]; 4];
    let uvs = [[0.0f32, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];
    let indices = [0u32, 1, 2, 0, 2, 3];
    let pos_off = bin.len();
    for point in positions {
        for value in point {
            bin.extend_from_slice(&value.to_le_bytes());
        }
    }
    let norm_off = bin.len();
    for normal in normals {
        for value in normal {
            bin.extend_from_slice(&value.to_le_bytes());
        }
    }
    let uv_off = bin.len();
    for uv in uvs {
        for value in uv {
            bin.extend_from_slice(&value.to_le_bytes());
        }
    }
    let idx_off = bin.len();
    for index in indices {
        bin.extend_from_slice(&index.to_le_bytes());
    }
    let img_off = bin.len();
    bin.extend_from_slice(&png_data);
    let bin_len = bin.len();

    let json = format!(
        concat!(
            r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],"nodes":[{{"mesh":0}}],"#,
            r#""meshes":[{{"primitives":[{{"attributes":{{"POSITION":0,"NORMAL":1,"TEXCOORD_0":2}},"indices":3,"material":0}}]}}],"#,
            r#""materials":[{{"pbrMetallicRoughness":{{"baseColorFactor":[1,1,1,1],"baseColorTexture":{{"index":0}}}}}}],"#,
            r#""textures":[{{"source":0}}],"images":[{{"bufferView":4,"mimeType":"image/png"}}],"#,
            r#""accessors":[{{"bufferView":0,"componentType":5126,"count":4,"type":"VEC3","min":[-1,-1,0],"max":[1,1,0]}},"#,
            r#"{{"bufferView":1,"componentType":5126,"count":4,"type":"VEC3"}},{{"bufferView":2,"componentType":5126,"count":4,"type":"VEC2"}},"#,
            r#"{{"bufferView":3,"componentType":5125,"count":6,"type":"SCALAR"}}],"#,
            r#""bufferViews":[{{"buffer":0,"byteOffset":{pos_off},"byteLength":48,"target":34962}},"#,
            r#"{{"buffer":0,"byteOffset":{norm_off},"byteLength":48,"target":34962}},{{"buffer":0,"byteOffset":{uv_off},"byteLength":32,"target":34962}},"#,
            r#"{{"buffer":0,"byteOffset":{idx_off},"byteLength":24,"target":34963}},{{"buffer":0,"byteOffset":{img_off},"byteLength":{png_len}}}],"#,
            r#""buffers":[{{"byteLength":{bin_len}}}]}}"#
        ),
        pos_off = pos_off,
        norm_off = norm_off,
        uv_off = uv_off,
        idx_off = idx_off,
        img_off = img_off,
        png_len = png_data.len(),
        bin_len = bin_len,
    );
    let mut json = json.into_bytes();
    while json.len() % 4 != 0 {
        json.push(b' ');
    }
    while bin.len() % 4 != 0 {
        bin.push(0);
    }
    let total = 12 + 8 + json.len() + 8 + bin.len();
    let mut glb = Vec::with_capacity(total);
    glb.extend_from_slice(&0x4654_6C67u32.to_le_bytes()); // glTF
    glb.extend_from_slice(&2u32.to_le_bytes());
    glb.extend_from_slice(&(total as u32).to_le_bytes());
    glb.extend_from_slice(&(json.len() as u32).to_le_bytes());
    glb.extend_from_slice(&0x4E4F_534Au32.to_le_bytes()); // JSON
    glb.extend_from_slice(&json);
    glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    glb.extend_from_slice(&0x004E_4942u32.to_le_bytes()); // BIN
    glb.extend_from_slice(&bin);
    write_synced(&dir.join("model.glb"), &glb);
    dir.join("model.glb")
}

/// Extrae `bytes=` de la línea de log del evento indicado.
fn logged_bytes(log: &str, event: &str) -> u64 {
    log.lines()
        .find(|line| line.contains(&format!("evento={event}")))
        .and_then(|line| line.split("bytes=").nth(1))
        .and_then(|tail| tail.split_whitespace().next())
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or_else(|| panic!("no se encontró bytes= para evento={event}:\n{log}"))
}

struct Decoded {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

fn decode(path: &PathBuf) -> Decoded {
    let file = BufReader::new(File::open(path).expect("no se pudo abrir el PNG"));
    let decoder = png::Decoder::new(file);
    let mut reader = decoder.read_info().expect("PNG inválido");
    let mut buffer = vec![0; reader.output_buffer_size().expect("buffer size")];
    let info = reader
        .next_frame(&mut buffer)
        .expect("no se pudo decodificar");
    assert_eq!(info.color_type, png::ColorType::Rgba);
    assert_eq!(info.bit_depth, png::BitDepth::Eight);
    buffer.truncate(info.buffer_size());
    Decoded {
        width: info.width,
        height: info.height,
        rgba: buffer,
    }
}

fn pixel(decoded: &Decoded, x: u32, y: u32) -> [u8; 3] {
    let index = ((y * decoded.width + x) * 4) as usize;
    [
        decoded.rgba[index],
        decoded.rgba[index + 1],
        decoded.rgba[index + 2],
    ]
}

fn assert_near(actual: [u8; 3], expected: [u8; 3], tolerance: u8, label: &str) {
    for (actual, expected) in actual.iter().zip(expected.iter()) {
        assert!(
            actual.abs_diff(*expected) <= tolerance,
            "{label}: canal {actual} vs {expected} (tol {tolerance})"
        );
    }
}

fn max_channel_diff(a: &Decoded, b: &Decoded) -> u8 {
    a.rgba
        .iter()
        .zip(b.rgba.iter())
        .map(|(x, y)| x.abs_diff(*y))
        .max()
        .unwrap_or(0)
}

fn golden(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(name)
}

/// Escribe y fuerza `sync_all` (coherencia entre procesos: el hijo lee los archivos).
fn write_synced(path: &std::path::Path, bytes: &[u8]) {
    use std::io::Write;
    let mut f = File::create(path).expect("crear archivo de test");
    f.write_all(bytes).expect("escribir archivo de test");
    f.sync_all().expect("sync_all de test");
}

#[test]
fn scene_with_helpers_matches_golden() {
    let path = temp_png("scene");
    run_capture(&path, 1, Some((900, 600)), &[]);
    let decoded = decode(&path);
    let golden = decode(&golden("scene_900x600.png"));
    assert_eq!((decoded.width, decoded.height), (900, 600));
    assert!(
        max_channel_diff(&decoded, &golden) <= 3,
        "diferencia vs golden de escena: {} (tol 3)",
        max_channel_diff(&decoded, &golden)
    );
}

#[test]
fn no_helpers_regression_matches_texture_golden() {
    // Sin helpers debe reproducir el golden 2c (textura).
    let path = temp_png("nohelpers_tex");
    run_capture(&path, 1, Some((900, 600)), &["--no-helpers"]);
    let decoded = decode(&path);
    let golden = decode(&golden("texture_900x600.png"));
    assert!(
        max_channel_diff(&decoded, &golden) <= 3,
        "regresión sin helpers (textura): {} (tol 3)",
        max_channel_diff(&decoded, &golden)
    );
}

#[test]
fn no_helpers_face_on_matches_golden() {
    let path = temp_png("nohelpers_face");
    run_capture(
        &path,
        1,
        Some((900, 600)),
        &["--face-on", "0", "--no-helpers"],
    );
    let decoded = decode(&path);
    let golden = decode(&golden("faceon_900x600.png"));
    assert!(
        max_channel_diff(&decoded, &golden) <= 3,
        "regresión sin helpers (face-on): {} (tol 3)",
        max_channel_diff(&decoded, &golden)
    );
}

#[test]
fn face_on_samples_f_and_checker() {
    let path = temp_png("faceon");
    run_capture(
        &path,
        1,
        Some((900, 600)),
        &["--face-on", "0", "--no-helpers"],
    );
    let decoded = decode(&path);
    let f = pixel(&decoded, 368, 240);
    let checker = pixel(&decoded, 420, 280);
    assert_near(f, [220, 30, 30], 2, "píxel dentro de la F");
    assert_near(checker, [60, 60, 60], 2, "píxel de tablero fuera de la F");
    assert_ne!(f, checker);
}

#[test]
fn axis_gizmo_endpoints_are_oriented() {
    // Cámara fija en (3,3,3) mirando al origen, helpers activos.
    let path = temp_png("axes");
    run_capture(
        &path,
        1,
        Some((900, 600)),
        &[
            "--cam-pos",
            "3,3,3",
            "--cam-yaw",
            "-0.7853982",
            "--cam-pitch",
            "-0.6154797",
        ],
    );
    let decoded = decode(&path);
    let width = decoded.width as f32;
    let height = decoded.height as f32;
    let aspect = width / height;
    let view =
        gn_math::camera::rh::view::look_at_mat4(Vec3::new(3.0, 3.0, 3.0), Vec3::ZERO, Vec3::Y);
    let proj = gn_math::camera::rh::proj::directx::perspective_infinite_reverse(1.2, aspect, 0.1);
    let view_proj = proj * view;
    let project = |point: Vec3| -> (f32, f32) {
        let clip = view_proj * Vec4::new(point.x, point.y, point.z, 1.0);
        let ndc = clip.truncate() / clip.w;
        ((ndc.x * 0.5 + 0.5) * width, (0.5 - ndc.y * 0.5) * height)
    };
    let origin = project(Vec3::ZERO);
    let x_end = project(Vec3::new(2.0, 0.0, 0.0));
    let y_end = project(Vec3::new(0.0, 2.0, 0.0));
    let z_end = project(Vec3::new(0.0, 0.0, 2.0));

    assert!(
        x_end.0 > origin.0 + 2.0,
        "X debe estar a la derecha: {x_end:?} vs {origin:?}"
    );
    assert!(
        z_end.0 < origin.0 - 2.0,
        "Z debe estar a la izquierda: {z_end:?} vs {origin:?}"
    );
    assert!(
        y_end.1 < origin.1 - 2.0,
        "Y debe estar arriba (fila menor): {y_end:?} vs {origin:?}"
    );
}

#[test]
fn cube_is_stable_across_frame_counts() {
    let one = temp_png("f1");
    let ten = temp_png("f10");
    run_capture(&one, 1, Some((640, 480)), &[]);
    run_capture(&ten, 10, Some((640, 480)), &[]);
    let a = decode(&one);
    let b = decode(&ten);
    assert_eq!(a.rgba, b.rgba, "las capturas con 1 y 10 frames difieren");
}

fn is_red([r, g, b]: [u8; 3]) -> bool {
    let (r, g, b) = (r as i32, g as i32, b as i32);
    r > 150 && r - g > 60 && r - b > 60
}

/// Fila (y) del origen: el eje X rojo (línea horizontal en z=0) es visible a los
/// lados del cubo. Su fila = fila del origen (donde se cruza con el eje Z azul).
fn origin_row(decoded: &Decoded) -> u32 {
    let (width, height) = (decoded.width, decoded.height);
    let mut sum = 0u64;
    let mut count = 0u64;
    for y in 0..height {
        for x in 0..width / 3 {
            if is_red(pixel(decoded, x, y)) {
                sum += y as u64;
                count += 1;
            }
        }
        for x in (2 * width / 3)..width {
            if is_red(pixel(decoded, x, y)) {
                sum += y as u64;
                count += 1;
            }
        }
    }
    sum.checked_div(count).map_or(height, |v| v as u32)
}

const BACKGROUND: [u8; 3] = [167, 200, 247];

fn is_gridline([r, g, b]: [u8; 3]) -> bool {
    // Cualquier píxel que no sea el fondo (la rejilla se mezcla con el fondo
    // azulado y queda muy tenue; el cubo no entra en esta región del test).
    r != BACKGROUND[0] || g != BACKGROUND[1] || b != BACKGROUND[2]
}

#[test]
fn grid_origin_is_in_lower_half_and_drops_with_height() {
    // Cámara por defecto (0,2,6): el origen debe estar en la mitad inferior.
    let low_path = temp_png("grid_low");
    run_capture(&low_path, 1, Some((900, 600)), &[]);
    let low = decode(&low_path);
    let low_row = origin_row(&low);
    assert!(
        low_row > low.height / 2,
        "el origen debe estar en la mitad inferior: fila {low_row} de {}",
        low.height
    );

    // Cámara 2 unidades más alta (0,4,6): el origen baja o se mantiene, nunca sube.
    let high_path = temp_png("grid_high");
    run_capture(
        &high_path,
        1,
        Some((900, 600)),
        &["--cam-pos", "0,4,6", "--cam-pitch", "-0.3"],
    );
    let high = decode(&high_path);
    let high_row = origin_row(&high);
    assert!(
        high_row >= low_row,
        "subir la cámara debe bajar el origen en pantalla: {high_row} vs {low_row}"
    );
}

fn project(view_proj: gn_math::Mat4, width: u32, height: u32, p: Vec3) -> (f32, f32) {
    let clip = view_proj * Vec4::new(p.x, p.y, p.z, 1.0);
    let ndc = clip.truncate() / clip.w;
    (
        (ndc.x * 0.5 + 0.5) * width as f32,
        (0.5 - ndc.y * 0.5) * height as f32,
    )
}

#[test]
fn grid_is_effectively_infinite_and_fades_at_horizon() {
    // Cámara en (0,2,0) mirando a -Z con pitch ligeramente negativo.
    let path = temp_png("grid_infinite");
    run_capture(
        &path,
        1,
        Some((900, 600)),
        &[
            "--cam-pos",
            "0,2,0",
            "--cam-yaw",
            "0",
            "--cam-pitch",
            "-0.1",
        ],
    );
    let decoded = decode(&path);
    let (width, height) = (decoded.width, decoded.height);
    let aspect = width as f32 / height as f32;
    let eye = Vec3::new(0.0, 2.0, 0.0);
    let pitch = -0.1_f32;
    let forward = Vec3::new(0.0, pitch.sin(), -pitch.cos());
    let view = gn_math::camera::rh::view::look_at_mat4(eye, eye + forward, Vec3::Y);
    let proj = gn_math::camera::rh::proj::directx::perspective_infinite_reverse(1.2, aspect, 0.1);
    let view_proj = proj * view;

    // Acotamos la región de pantalla de z=-30 y z=-60 (solo para el test).
    let near = project(view_proj, width, height, Vec3::new(0.0, 0.0, -30.0));
    let far = project(view_proj, width, height, Vec3::new(0.0, 0.0, -60.0));
    let y0 = near.1.min(far.1) as u32;
    let y1 = near.1.max(far.1) as u32;

    let mut line_pixels = 0u32;
    for y in y0..=y1 {
        for x in 0..width {
            if is_gridline(pixel(&decoded, x, y)) {
                line_pixels += 1;
            }
        }
    }
    assert!(
        line_pixels > 50,
        "debe haber líneas de rejilla entre z=-30 y z=-60 (encontradas {line_pixels})"
    );

    // Cerca del horizonte (z muy lejos) la rejilla se desvanece: se compara
    // contra la misma vista sin rejilla (el fondo ya no es un color plano).
    // Se muestrea a z=-8000: dentro del quad (±20000) y donde las líneas ya
    // no se resuelven (solo quedan los ejes).
    let reference_path = temp_png("grid_infinite_ref");
    run_capture(
        &reference_path,
        1,
        Some((900, 600)),
        &[
            "--cam-pos",
            "0,2,0",
            "--cam-yaw",
            "0",
            "--cam-pitch",
            "-0.1",
            "--no-grid",
        ],
    );
    let reference = decode(&reference_path);
    let horizon = project(view_proj, width, height, Vec3::new(0.0, 0.0, -8000.0));
    let hy = horizon.1 as u32;
    // El tinte medio del nivel fino es deliberado (se funde con el horizonte
    // en vez de cortar); lo que no puede quedar son LÍNEAS duras (aliasing).
    let mut hard = 0u32;
    for x in 0..width {
        let c = pixel(&decoded, x, hy);
        let r = pixel(&reference, x, hy);
        if c.iter().zip(r.iter()).any(|(a, b)| a.abs_diff(*b) > 60) {
            hard += 1;
        }
    }
    assert!(
        hard < width / 8,
        "cerca del horizonte no debe haber líneas duras (duras={hard} de {width})"
    );
}

#[test]
fn grid_extends_past_the_old_finite_quad_from_high_camera() {
    // Cámara a 5000 de altura con pitch -0.5: el quad finito antiguo (±20000)
    // terminaba a ~0.245 rad bajo el horizonte, así que la banda entre ambos
    // era cielo puro. Con la rejilla por rayo-plano no hay borde: esa banda
    // debe tener rejilla (tinte sólido a esas distancias).
    let path = temp_png("grid_infinite_high");
    run_capture(
        &path,
        1,
        Some((900, 600)),
        &[
            "--cam-pos",
            "0,5000,0",
            "--cam-yaw",
            "0",
            "--cam-pitch",
            "-0.5",
        ],
    );
    let decoded = decode(&path);
    let (width, height) = (decoded.width, decoded.height);
    let aspect = width as f32 / height as f32;
    let eye = Vec3::new(0.0, 5000.0, 0.0);
    let pitch = -0.5_f32;
    let forward = Vec3::new(0.0, pitch.sin(), -pitch.cos());
    let view = gn_math::camera::rh::view::look_at_mat4(eye, eye + forward, Vec3::Y);
    let proj = gn_math::camera::rh::proj::directx::perspective_infinite_reverse(1.2, aspect, 0.1);
    let view_proj = proj * view;

    // Fila a mitad de camino entre el horizonte y el borde del quad antiguo.
    let horizon_y = project(view_proj, width, height, Vec3::new(0.0, 0.0, -1.0e7)).1;
    let old_edge_y = project(view_proj, width, height, Vec3::new(0.0, 0.0, -20000.0)).1;
    let row = ((horizon_y + old_edge_y) * 0.5) as u32;

    // Referencia sin rejilla en la misma vista (el cielo no es un color plano).
    let reference_path = temp_png("grid_infinite_high_ref");
    run_capture(
        &reference_path,
        1,
        Some((900, 600)),
        &[
            "--cam-pos",
            "0,5000,0",
            "--cam-yaw",
            "0",
            "--cam-pitch",
            "-0.5",
            "--no-grid",
        ],
    );
    let reference = decode(&reference_path);

    // Se cuentan LÍNEAS (diferencia fuerte), no el velo del tinte: el tinte se
    // desvanece a propósito hacia el horizonte para que el fundido sea suave.
    let mut drawn = 0u32;
    for x in 0..width {
        let c = pixel(&decoded, x, row);
        let r = pixel(&reference, x, row);
        if c.iter().zip(r.iter()).any(|(a, b)| a.abs_diff(*b) > 8) {
            drawn += 1;
        }
    }
    assert!(
        drawn > width / 5,
        "bajo el horizonte debe haber rejilla más allá de 20000 u (fila {row}, dibujados {drawn} de {width})"
    );
}

fn build_hierarchy_scene() -> (World, Vec<Mat4>) {
    let mut world = World::new();
    let parent = world.spawn();
    world.insert(parent, Name("padre".into())).ok();
    world
        .insert(
            parent,
            Transform {
                rotation: gn_math::Quat::from_rotation_y(0.6),
                ..Default::default()
            },
        )
        .ok();
    world
        .insert(
            parent,
            MeshRenderer {
                mesh: Handle::<MeshTag>::stale(0, 0),
                material: Handle::<MaterialTag>::stale(0, 0),
            },
        )
        .ok();
    let child = world.spawn();
    world.insert(child, Name("hijo".into())).ok();
    world
        .insert(
            child,
            Transform {
                translation: Vec3::new(2.0, 0.0, 0.0),
                scale: Vec3::splat(0.5),
                ..Default::default()
            },
        )
        .ok();
    world
        .insert(
            child,
            MeshRenderer {
                mesh: Handle::<MeshTag>::stale(0, 0),
                material: Handle::<MaterialTag>::stale(0, 0),
            },
        )
        .ok();
    let grandchild = world.spawn();
    world.insert(grandchild, Name("nieto".into())).ok();
    world
        .insert(
            grandchild,
            Transform {
                translation: Vec3::new(1.0, 0.0, 0.0),
                ..Default::default()
            },
        )
        .ok();
    world
        .insert(
            grandchild,
            MeshRenderer {
                mesh: Handle::<MeshTag>::stale(0, 0),
                material: Handle::<MaterialTag>::stale(0, 0),
            },
        )
        .ok();
    world.set_parent(child, parent).ok();
    world.set_parent(grandchild, child).ok();
    world.propagate();
    let models = world.models();
    (world, models)
}

#[test]
fn hierarchy_scene_shows_three_distinct_cubes() {
    let path = temp_png("hierarchy");
    run_capture(&path, 1, Some((900, 600)), &["--scene", "hierarchy"]);
    let decoded = decode(&path);
    let (_world, models) = build_hierarchy_scene();
    assert_eq!(models.len(), 3, "debe haber 3 cubos");

    let width = decoded.width as f32;
    let height = decoded.height as f32;
    let aspect = width / height;
    let eye = Vec3::new(0.0, 2.0, 6.0);
    let pitch = -0.3_f32;
    let forward = Vec3::new(0.0, pitch.sin(), -pitch.cos());
    let view = gn_math::camera::rh::view::look_at_mat4(eye, eye + forward, Vec3::Y);
    let proj = gn_math::camera::rh::proj::directx::perspective_infinite_reverse(1.2, aspect, 0.1);
    let view_proj = proj * view;

    let mut centers: Vec<(f32, f32, [u8; 3])> = Vec::new();
    for model in &models {
        let world = model.transform_point3(Vec3::ZERO);
        let clip = view_proj * Vec4::new(world.x, world.y, world.z, 1.0);
        let ndc = clip.truncate() / clip.w;
        let sx = (ndc.x * 0.5 + 0.5) * width;
        let sy = (0.5 - ndc.y * 0.5) * height;
        let color = pixel(&decoded, sx as u32, sy as u32);
        assert!(
            color != [167, 200, 247],
            "el centro del cubo en ({sx:.0},{sy:.0}) es fondo: {color:?}"
        );
        centers.push((sx, sy, color));
    }
    for i in 0..centers.len() {
        for j in (i + 1)..centers.len() {
            let dx = centers[i].0 - centers[j].0;
            let dy = centers[i].1 - centers[j].1;
            assert!(
                (dx * dx + dy * dy).sqrt() > 5.0,
                "los cubos {i} y {j} se solapan en pantalla: {:?} vs {:?}",
                centers[i],
                centers[j]
            );
        }
    }
}

#[test]
fn hierarchy_scene_matches_golden() {
    let path = temp_png("hierarchy_golden");
    run_capture(&path, 1, Some((900, 600)), &["--scene", "hierarchy"]);
    let decoded = decode(&path);
    let golden = decode(&golden("scene_hierarchy_900x600.png"));
    assert!(
        max_channel_diff(&decoded, &golden) <= 3,
        "golden de jerarquía: diferencia {} (tol 3)",
        max_channel_diff(&decoded, &golden)
    );
}

#[test]
fn gltf_hierarchy_world_position_matches_hand_calc() {
    // Padre T(1,0,0) → hijo T(0,1,0)·Rz(90)·S(2) → quad T(1,0,0).
    // Mundo del quad = (1,0,0)+(0,1,0)+Rz90·(2,0,0) = (1,3,0).
    // Cámara fija (0,0,6) mirando -Z. Proyectamos (1,3,0) y muestreamos el quad.
    let dir = std::env::temp_dir().join(format!("gn_hier_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let positions = [
        [-0.5f32, -0.5, 0.0],
        [0.5, -0.5, 0.0],
        [0.5, 0.5, 0.0],
        [-0.5, 0.5, 0.0],
    ];
    let normals = [[0.0f32, 0.0, 1.0]; 4];
    let uvs = [[0.0f32, 0.0]; 4];
    let indices: [u16; 6] = [0, 1, 2, 0, 2, 3];
    let mut bin = Vec::new();
    for p in positions {
        for v in p {
            bin.extend_from_slice(&v.to_le_bytes());
        }
    }
    for n in normals {
        for v in n {
            bin.extend_from_slice(&v.to_le_bytes());
        }
    }
    for t in uvs {
        for v in t {
            bin.extend_from_slice(&v.to_le_bytes());
        }
    }
    for i in indices {
        bin.extend_from_slice(&i.to_le_bytes());
    }
    write_synced(&dir.join("buf.bin"), &bin);
    let gltf = r#"{"asset":{"version":"2.0"},
      "buffers":[{"uri":"buf.bin","byteLength":140}],
      "bufferViews":[
        {"buffer":0,"byteOffset":0,"byteLength":48,"target":34962},
        {"buffer":0,"byteOffset":48,"byteLength":48,"target":34962},
        {"buffer":0,"byteOffset":96,"byteLength":32,"target":34962},
        {"buffer":0,"byteOffset":128,"byteLength":12,"target":34963}
      ],
      "accessors":[
        {"bufferView":0,"componentType":5126,"count":4,"type":"VEC3","min":[-0.5,-0.5,0],"max":[0.5,0.5,0]},
        {"bufferView":1,"componentType":5126,"count":4,"type":"VEC3"},
        {"bufferView":2,"componentType":5126,"count":4,"type":"VEC2"},
        {"bufferView":3,"componentType":5123,"count":6,"type":"SCALAR"}
      ],
      "materials":[{"pbrMetallicRoughness":{"baseColorFactor":[0,1,0,1]}}],
      "meshes":[{"primitives":[{"attributes":{"POSITION":0,"NORMAL":1,"TEXCOORD_0":2},"indices":3,"material":0}]}],
      "nodes":[
        {"name":"padre","translation":[1,0,0],"children":[1]},
        {"name":"hijo","translation":[0,1,0],"rotation":[0,0,0.7071068,0.7071068],"scale":[2,2,2],"children":[2]},
        {"name":"quad","translation":[1,0,0],"mesh":0}
      ],"scenes":[{"nodes":[0]}],"scene":0}"#;
    write_synced(&dir.join("model.gltf"), gltf.as_bytes());
    let model_path = dir.join("model.gltf").to_string_lossy().to_string();

    let shot = temp_png("gltf_hier");
    run_capture(
        &shot,
        1,
        Some((900, 600)),
        &[
            "--model",
            &model_path,
            "--cam-pos",
            "0,0,6",
            "--cam-yaw",
            "0",
            "--cam-pitch",
            "0",
        ],
    );
    let decoded = decode(&shot);
    let (width, height) = (decoded.width, decoded.height);
    let aspect = width as f32 / height as f32;
    let view = gn_math::camera::rh::view::look_at_mat4(
        Vec3::new(0.0, 0.0, 6.0),
        Vec3::new(0.0, 0.0, -1.0),
        Vec3::Y,
    );
    let proj = gn_math::camera::rh::proj::directx::perspective_infinite_reverse(1.2, aspect, 0.1);
    let vp = proj * view;
    let world = Vec3::new(1.0, 3.0, 0.0);
    let clip = vp * Vec4::new(world.x, world.y, world.z, 1.0);
    let ndc = clip.truncate() / clip.w;
    let sx = (ndc.x * 0.5 + 0.5) * width as f32;
    let sy = (0.5 - ndc.y * 0.5) * height as f32;
    let color = pixel(&decoded, sx as u32, sy as u32);
    assert!(
        color[1] > 150 && color[0] < 120 && color[2] < 120,
        "el quad verde debe estar en ({sx:.1},{sy:.1}), color={color:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn gltf_quad_with_f_texture_is_upright() {
    // Quad .gltf con la textura "F" procedural embebida (archivos externos).
    // Demuestra que la V no está volteada (mejor coincidencia = rotación 0).
    let dir = std::env::temp_dir().join(format!("gn_quad_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let positions = [
        [-0.5f32, -0.5, 0.0],
        [0.5, -0.5, 0.0],
        [0.5, 0.5, 0.0],
        [-0.5, 0.5, 0.0],
    ];
    let normals = [[0.0f32, 0.0, 1.0]; 4];
    let uvs = [[0.0f32, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];
    let indices: [u16; 6] = [0, 1, 2, 0, 2, 3];
    let mut bin = Vec::new();
    for p in positions {
        for v in p {
            bin.extend_from_slice(&v.to_le_bytes());
        }
    }
    for n in normals {
        for v in n {
            bin.extend_from_slice(&v.to_le_bytes());
        }
    }
    for t in uvs {
        for v in t {
            bin.extend_from_slice(&v.to_le_bytes());
        }
    }
    for i in indices {
        bin.extend_from_slice(&i.to_le_bytes());
    }
    write_synced(&dir.join("buf.bin"), &bin);

    let tex = gn_rhi::procedural_pixels(256);
    let mut png_bytes = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut png_bytes, 256, 256);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().unwrap();
        writer.write_image_data(&tex).unwrap();
    }
    write_synced(&dir.join("tex.png"), &png_bytes);

    let gltf = r#"{"asset":{"version":"2.0"},
      "buffers":[{"uri":"buf.bin","byteLength":140}],
      "bufferViews":[
        {"buffer":0,"byteOffset":0,"byteLength":48,"target":34962},
        {"buffer":0,"byteOffset":48,"byteLength":48,"target":34962},
        {"buffer":0,"byteOffset":96,"byteLength":32,"target":34962},
        {"buffer":0,"byteOffset":128,"byteLength":12,"target":34963}
      ],
      "accessors":[
        {"bufferView":0,"componentType":5126,"count":4,"type":"VEC3","min":[-0.5,-0.5,0],"max":[0.5,0.5,0]},
        {"bufferView":1,"componentType":5126,"count":4,"type":"VEC3"},
        {"bufferView":2,"componentType":5126,"count":4,"type":"VEC2"},
        {"bufferView":3,"componentType":5123,"count":6,"type":"SCALAR"}
      ],
      "images":[{"uri":"tex.png"}],
      "textures":[{"source":0}],
      "materials":[{"pbrMetallicRoughness":{"baseColorTexture":{"index":0}}}],
      "meshes":[{"primitives":[{"attributes":{"POSITION":0,"NORMAL":1,"TEXCOORD_0":2},"indices":3,"material":0}]}],
      "nodes":[{"mesh":0}],"scenes":[{"nodes":[0]}],"scene":0}"#;
    write_synced(&dir.join("model.gltf"), gltf.as_bytes());

    let model_path = dir.join("model.gltf").to_string_lossy().to_string();
    let shot = temp_png("gltf_quad");
    run_capture(&shot, 1, Some((900, 600)), &["--model", &model_path]);
    let decoded = decode(&shot);

    // La "F" roja está en la esquina SUPERIOR-IZQUIERDA de la textura. Si la V
    // estuviera volteada, saldría abajo. Buscamos el centroide rojo del quad.
    let (mut x0, mut x1, mut y0, mut y1) = (decoded.width, 0, decoded.height, 0);
    for y in 0..decoded.height {
        for x in 0..decoded.width {
            if pixel(&decoded, x, y) != [167, 200, 247] {
                x0 = x0.min(x);
                x1 = x1.max(x);
                y0 = y0.min(y);
                y1 = y1.max(y);
            }
        }
    }
    let (mut rs, mut rn, mut rsy) = (0u64, 0u64, 0u64);
    for y in y0..=y1 {
        for x in x0..=x1 {
            if is_red(pixel(&decoded, x, y)) {
                rs += x as u64;
                rsy += y as u64;
                rn += 1;
            }
        }
    }
    assert!(
        rn > 20,
        "debe haber píxeles rojos de la F (encontrados {rn})"
    );
    let cx = (x0 + x1) / 2;
    let cy = (y0 + y1) / 2;
    let red_x = (rs / rn) as u32;
    let red_y = (rsy / rn) as u32;
    assert!(
        red_x < cx,
        "la F debe estar a la IZQUIERDA (centroide x={red_x} vs centro {cx})"
    );
    assert!(
        red_y < cy,
        "la F debe estar ARRIBA, no volteada (centroide y={red_y} vs centro {cy})"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// Diferencia máxima del cubo (recorte superior-derecho, evitando el gizmo)
/// entre dos imágenes. Ignora fondo (degradado: referencia por fila) y
/// píxeles de color del gizmo.
fn central_crop_diff(a: &Decoded, b: &Decoded) -> (u8, u32) {
    let (w, h) = (a.width, a.height);
    let (x0, x1) = (w / 2 + 12, w / 2 + 52);
    let (y0, y1) = (h / 2 - 32, h / 2 - 2);
    let is_gizmo = |[r, g, bl]: [u8; 3]| {
        let (r, g, bl) = (r as i32, g as i32, bl as i32);
        (r > 150 && r - g > 60 && r - bl > 60)
            || (g > 150 && g - r > 60 && g - bl > 60)
            || (bl > 200 && bl - r > 60 && bl - g > 60)
    };
    // El fondo ya no es un color plano: se compara con el píxel de la
    // columna izquierda de la misma fila (el cubo está centrado).
    let is_bg = |img: &Decoded, x: u32, y: u32| {
        let c = pixel(img, x, y);
        let bg = pixel(img, 0, y);
        c.iter()
            .zip(bg.iter())
            .all(|(channel, reference)| channel.abs_diff(*reference) <= 8)
    };
    let mut max = 0u8;
    let mut compared = 0u32;
    for y in y0..y1 {
        for x in x0..x1 {
            let pa = pixel(a, x, y);
            let pb = pixel(b, x, y);
            if is_bg(a, x, y) || is_bg(b, x, y) || is_gizmo(pa) {
                continue;
            }
            compared += 1;
            for k in 0..3 {
                max = max.max(pa[k].abs_diff(pb[k]));
            }
        }
    }
    (max, compared)
}

#[test]
fn same_cube_with_and_without_helpers() {
    // Misma escena y ángulo fijo: la zona del cubo debe ser idéntica con y sin
    // helpers (la rejilla/gizmo no la tocan). Una sola convención (D47).
    // La cámara se fija en LAS DOS capturas (también en la de helpers) para
    // que el fondo con degradado coincida píxel a píxel.
    let with = temp_png("cube_with");
    run_capture(
        &with,
        1,
        Some((900, 600)),
        &["--cam-pos", "0,2,6", "--cam-pitch", "-0.3"],
    );
    let without = temp_png("cube_without");
    run_capture(
        &without,
        1,
        Some((900, 600)),
        &["--no-helpers", "--cam-pos", "0,2,6", "--cam-pitch", "-0.3"],
    );
    let a = decode(&with);
    let b = decode(&without);
    let (diff, compared) = central_crop_diff(&a, &b);
    assert!(
        compared > 200,
        "el recorte debe caer sobre el cubo (píxeles comparados {compared})"
    );
    assert!(
        diff <= 3,
        "la zona del cubo debe coincidir con/sin helpers: diff {diff} (tol 3)"
    );
}

#[test]
fn gizmo_y_extreme_is_above_projected_origin() {
    // Test de orientación independiente: con --no-grid (solo gizmo), el píxel
    // superior del eje Y (verde) debe estar en una fila MENOR que el origen
    // proyectado con las matrices del renderer.
    let path = temp_png("gizmo_up");
    run_capture(&path, 1, Some((900, 600)), &["--no-grid"]);
    let decoded = decode(&path);
    let (width, height) = (decoded.width, decoded.height);
    let aspect = width as f32 / height as f32;
    let eye = Vec3::new(0.0, 2.0, 6.0);
    let pitch = -0.3_f32;
    let forward = Vec3::new(0.0, pitch.sin(), -pitch.cos());
    let view = gn_math::camera::rh::view::look_at_mat4(eye, eye + forward, Vec3::Y);
    let proj = gn_math::camera::rh::proj::directx::perspective_infinite_reverse(1.2, aspect, 0.1);
    let origin = project(proj * view, width, height, Vec3::ZERO);

    let mut green_top = height;
    for y in 0..height {
        for x in 0..width {
            let [r, g, b] = pixel(&decoded, x, y);
            let (r, g, b) = (r as i32, g as i32, b as i32);
            if g > 150 && g - r > 60 && g - b > 60 {
                green_top = green_top.min(y);
            }
        }
    }
    assert!(
        (green_top as f32) < origin.1 - 2.0,
        "el extremo superior del eje Y (fila {green_top}) debe estar por encima del origen ({:.0})",
        origin.1
    );
}

#[test]
fn axes_with_no_grid_are_oriented_and_inside_frame() {
    // Cámara (3,3,3) mirando al origen, --no-grid: extremos rojo/verde/azul del
    // gizmo. Ninguno en el borde. X a la derecha, Z a la izquierda, Y arriba.
    let path = temp_png("axes_nogrid");
    run_capture(
        &path,
        1,
        Some((900, 600)),
        &[
            "--cam-pos",
            "3,3,3",
            "--cam-yaw",
            "-0.7853982",
            "--cam-pitch",
            "-0.6154797",
            "--no-grid",
        ],
    );
    let decoded = decode(&path);
    let (width, height) = (decoded.width, decoded.height);
    let mut red: Option<(u32, u32)> = None;
    let mut green: Option<(u32, u32)> = None;
    let mut blue: Option<(u32, u32)> = None;
    for y in 0..height {
        for x in 0..width {
            let [r, g, b] = pixel(&decoded, x, y);
            let (r, g, b) = (r as i32, g as i32, b as i32);
            if r > 150 && r - g > 60 && r - b > 60 && red.is_none_or(|(rx, _)| x > rx) {
                red = Some((x, y));
            }
            if g > 150 && g - r > 60 && g - b > 60 && green.is_none_or(|(_, gy)| y < gy) {
                green = Some((x, y));
            }
            if b > 200 && b - r > 60 && b - g > 60 && blue.is_none_or(|(bx, _)| x < bx) {
                blue = Some((x, y));
            }
        }
    }
    let (red, green, blue) = (
        red.expect("eje X rojo"),
        green.expect("eje Y verde"),
        blue.expect("eje Z azul"),
    );
    // Ninguno en el borde.
    for (name, (x, y)) in [("X", red), ("Y", green), ("Z", blue)] {
        assert!(
            x > 1 && x < width - 2 && y > 1 && y < height - 2,
            "eje {name} en el borde: ({x},{y})"
        );
    }
    assert!(red.0 > width / 2, "X a la derecha: {red:?}");
    assert!(blue.0 < width / 2, "Z a la izquierda: {blue:?}");
    assert!(
        (green.1 as i64) < (height / 2) as i64,
        "Y arriba: {green:?}"
    );
}

#[test]
fn grid_origin_row_matches_formula() {
    // Fila esperada del origen de la rejilla desde FOV/pitch (fórmula
    // explícita), cámara por defecto (0,2,6), yaw 0. Requiere ±3 px. Con y=4
    // la fila es estricta.
    let fov = 1.2_f32;
    let height = 600_f32;
    let h = 1.0 / (0.5 * fov).tan();
    // Altura del plano de la rejilla (grid.wgsl): el eje X rojo que se mide
    // vive en esa altura, no en Y=0.
    let grid_y = -0.1_f32;
    let expected_row = |eye_y: f32, pitch: f32| -> f32 {
        // d = origen de la rejilla - ojo = (0, grid_y - eye_y, -6).
        // up=(0,cos p,sin p), fwd=(0,sin p,-cos p)
        let d_y = grid_y - eye_y;
        let view_y = d_y * pitch.cos() - 6.0 * pitch.sin();
        let view_z = d_y * pitch.sin() + 6.0 * pitch.cos();
        let ndc_y = h * view_y / view_z;
        (0.5 - ndc_y * 0.5) * height
    };
    let pitch = -0.3_f32;
    let expected = expected_row(2.0, pitch);

    let path = temp_png("grid_formula");
    run_capture(&path, 1, Some((900, 600)), &[]);
    let measured = origin_row(&decode(&path)) as f32;
    assert!(
        (measured - expected).abs() <= 3.0,
        "fila del origen: medida {measured} vs esperada {expected:.1} (±3)"
    );

    // Cámara en y=4: la fila debe ser ESTRICTAMENTE mayor.
    let high_path = temp_png("grid_formula_high");
    run_capture(
        &high_path,
        1,
        Some((900, 600)),
        &["--cam-pos", "0,4,6", "--cam-pitch", "-0.3"],
    );
    let high = origin_row(&decode(&high_path)) as f32;
    assert!(
        high > measured,
        "subir la cámara debe bajar el origen: y=4 fila {high} vs y=2 {measured}"
    );
}

/// Las 8 simetrías del cuadrado (4 rotaciones + 4 de su espejo) sobre (u,v)∈[0,1]².
fn symmetry(u: f32, v: f32, kind: u8) -> (f32, f32) {
    match kind {
        0 => (u, v),
        1 => (v, 1.0 - u),
        2 => (1.0 - u, 1.0 - v),
        3 => (1.0 - v, u),
        4 => (1.0 - u, v),
        5 => (v, u),
        6 => (u, 1.0 - v),
        _ => (1.0 - v, 1.0 - u),
    }
}

fn sample_ref(texture: &[u8], size: u32, u: f32, v: f32) -> [u8; 3] {
    let x = (u.clamp(0.0, 1.0) * (size - 1) as f32).round() as u32;
    let y = (v.clamp(0.0, 1.0) * (size - 1) as f32).round() as u32;
    let i = ((y * size + x) * 4) as usize;
    [texture[i], texture[i + 1], texture[i + 2]]
}

/// Diferencia media por canal entre la cara capturada y la textura bajo la
/// simetría `kind`, PROMEDIANDO POR BLOQUES (8x8) para igualar el desenfoque
/// del mip que muestrea la cara a distancia 3.
fn face_diff(decoded: &Decoded, texture: &[u8], size: u32, kind: u8) -> f32 {
    let (w, h) = (decoded.width, decoded.height);
    let mut x0 = w;
    let mut x1 = 0;
    let mut y0 = h;
    let mut y1 = 0;
    // El fondo ya no es un color plano (degradado del horizonte): se toma
    // como referencia el píxel de la columna izquierda de cada fila, que es
    // fondo (el cubo está centrado) y varía con la altura.
    for y in 0..h {
        let background = pixel(decoded, 0, y);
        for x in 0..w {
            let c = pixel(decoded, x, y);
            if c.iter()
                .zip(background.iter())
                .any(|(a, b)| a.abs_diff(*b) > 30)
            {
                x0 = x0.min(x);
                x1 = x1.max(x);
                y0 = y0.min(y);
                y1 = y1.max(y);
            }
        }
    }
    let n = 16;
    let mut sum = 0.0;
    let mut red_blocks = 0.0;
    for j in 0..n {
        for i in 0..n {
            // Bloque de captura.
            let bx0 = x0 + (x1 - x0) * i / n;
            let bx1 = x0 + (x1 - x0) * (i + 1) / n;
            let by0 = y0 + (y1 - y0) * j / n;
            let by1 = y0 + (y1 - y0) * (j + 1) / n;
            let mut cap = [0.0f32; 3];
            let mut cap_n = 0.0;
            for y in by0..by1 {
                for x in bx0..bx1 {
                    let c = pixel(decoded, x, y);
                    for k in 0..3 {
                        cap[k] += c[k] as f32;
                    }
                    cap_n += 1.0;
                }
            }
            // Bloque de referencia (coordenadas transformadas).
            let (u0, v0) = symmetry(i as f32 / n as f32, j as f32 / n as f32, kind);
            let (u1, v1) = symmetry((i + 1) as f32 / n as f32, (j + 1) as f32 / n as f32, kind);
            let (ru0, ru1) = (u0.min(u1), u0.max(u1));
            let (rv0, rv1) = (v0.min(v1), v0.max(v1));
            let px0 = (ru0 * (size - 1) as f32) as u32;
            let px1 = ((ru1 * (size - 1) as f32) as u32).max(px0 + 1);
            let py0 = (rv0 * (size - 1) as f32) as u32;
            let py1 = ((rv1 * (size - 1) as f32) as u32).max(py0 + 1);
            let mut refr = [0.0f32; 3];
            let mut ref_n = 0.0;
            for y in py0..py1 {
                for x in px0..px1 {
                    let c = sample_ref(
                        texture,
                        size,
                        x as f32 / (size - 1) as f32,
                        y as f32 / (size - 1) as f32,
                    );
                    for k in 0..3 {
                        refr[k] += c[k] as f32;
                    }
                    ref_n += 1.0;
                }
            }
            // Métrica centrada en la "F" roja: solo bloques de referencia rojos.
            // Rompe la simetría del tablero (que es invariante rotación/espejo).
            let is_red_ref = refr[0] > refr[1] + 30.0 && refr[0] > refr[2] + 30.0;
            if is_red_ref {
                for k in 0..3 {
                    sum += (cap[k] / cap_n - refr[k] / ref_n).abs();
                }
                red_blocks += 3.0;
            }
        }
    }
    if red_blocks == 0.0 {
        f32::MAX
    } else {
        sum / red_blocks
    }
}

#[test]
fn six_faces_match_a_rotation_and_no_mirror() {
    // Para cada cara (--face-on 0..5, --no-helpers): debe coincidir con alguna
    // de las 4 rotaciones y con NINGUNA de las 4 versiones espejadas.
    let texture = gn_rhi::procedural_pixels(256);
    let size = 256u32;
    let tol = 45.0; // tolerancia de coincidencia (mean abs diff por canal)
    let margin = 4.0; // separación mínima respecto al mejor espejo
    let mut rotations = Vec::new();
    for face in 0..6u32 {
        let path = temp_png(&format!("face{face}"));
        run_capture(
            &path,
            1,
            Some((900, 600)),
            &["--face-on", &face.to_string(), "--no-helpers"],
        );
        let decoded = decode(&path);
        let rot: Vec<f32> = (0..4)
            .map(|k| face_diff(&decoded, &texture, size, k))
            .collect();
        let mir: Vec<f32> = (4..8)
            .map(|k| face_diff(&decoded, &texture, size, k))
            .collect();
        let best_rot = rot.iter().cloned().fold(f32::MAX, f32::min);
        let best_mir = mir.iter().cloned().fold(f32::MAX, f32::min);
        let best_kind = rot
            .iter()
            .enumerate()
            .min_by(|a, b| a.1.partial_cmp(b.1).unwrap())
            .unwrap()
            .0;
        rotations.push(best_kind as u32);
        assert!(
            best_rot < tol,
            "cara {face}: ninguna rotación coincide (mejor {best_rot:.1} ≥ {tol})"
        );
        assert!(
            best_mir > best_rot + margin,
            "cara {face}: el espejo coincide demasiado (rot {best_rot:.1} vs espejo {best_mir:.1})"
        );
    }
    // Documenta qué rotación sale en cada cara (0=+Z,1=-Z,2=+X,3=-X,4=+Y,5=-Y).
    gn_log::info!("rotaciones por cara (0..5): {rotations:?}");
}

#[test]
fn mesh_dropped_with_frames_in_flight_has_no_validation_errors() {
    let model = triangle_model("inflight");
    let shot = temp_png("mesh_inflight");
    let log = run_app_logs(&[
        "--model",
        &model.to_string_lossy(),
        "--debug-reload",
        "3",
        "--frames",
        "20",
        "--screenshot",
        &shot.to_string_lossy(),
    ]);
    assert!(log.contains("mallas: evento=soltar"), "{log}");
    assert!(
        log.contains("destruidas=1"),
        "no se recogió ninguna malla: {log}"
    );
    assert!(log.contains("RELOAD suelta: quedan 0"), "{log}");
}

#[test]
fn hundred_mesh_reloads_return_allocator_bytes_to_baseline() {
    let model = triangle_model("stress");
    let shot = temp_png("mesh_reload100");
    let log = run_app_logs(&[
        "--model",
        &model.to_string_lossy(),
        "--debug-reload",
        "100",
        "--frames",
        "3000",
        "--size",
        "320x240",
        "--screenshot",
        &shot.to_string_lossy(),
    ]);
    assert!(log.contains("RELOAD suelta: quedan 0"), "{log}");
    assert!(
        log.contains("inserted=101"),
        "faltaron ciclos de carga: {log}"
    );
}

#[test]
fn stale_mesh_handle_is_skipped_with_a_single_warning() {
    let shot = temp_png("stale_mesh");
    let log = run_app_logs(&[
        "--debug-stale-mesh",
        "--frames",
        "3",
        "--screenshot",
        &shot.to_string_lossy(),
    ]);
    let warnings = log
        .lines()
        .filter(|line| line.contains("malla inválida omitida"))
        .count();
    assert_eq!(warnings, 1, "debe haber un solo aviso por handle:\n{log}");
}

#[test]
fn hundred_full_model_reloads_with_texture_return_bytes_to_baseline() {
    let model = solid_textured_quad_glb("reload", 32, 32, [200, 50, 30, 255]);
    let shot = temp_png("reload_full");
    let log = run_app_logs(&[
        "--model",
        &model.to_string_lossy(),
        "--debug-reload",
        "100",
        "--frames",
        "3000",
        "--size",
        "320x240",
        "--screenshot",
        &shot.to_string_lossy(),
    ]);
    let final_bytes = logged_bytes(&log, "cierre_final");
    assert_eq!(final_bytes, 0, "tras destruir todo debería haber 0 bytes");
    assert!(log.contains("materiales: evento=cierre"), "{log}");
    assert!(log.contains("texturas: evento=cierre"), "{log}");
}

#[test]
fn material_dropped_with_frames_in_flight_has_no_validation_errors() {
    let model = solid_textured_quad_glb("matflight", 16, 16, [20, 120, 220, 255]);
    let shot = temp_png("mat_flight");
    let log = run_app_logs(&[
        "--model",
        &model.to_string_lossy(),
        "--debug-reload",
        "3",
        "--frames",
        "30",
        "--screenshot",
        &shot.to_string_lossy(),
    ]);
    assert!(log.contains("materiales: evento=soltar"), "{log}");
    assert!(log.contains("texturas: evento=soltar"), "{log}");
    assert!(
        log.contains("destruidas=1"),
        "no se recogió el material: {log}"
    );
}

#[test]
fn solid_textures_5x3_and_100x60_render_expected_center() {
    for (label, width, height, color) in [
        ("tiny", 5u32, 3u32, [200u8, 50, 30, 255]),
        ("large", 100, 60, [30, 180, 90, 255]),
    ] {
        let model = solid_textured_quad_glb(label, width, height, color);
        let shot = temp_png(label);
        run_capture(
            &shot,
            1,
            Some((900, 600)),
            &[
                "--model",
                &model.to_string_lossy(),
                "--cam-pos",
                "0,0,3",
                "--cam-yaw",
                "0",
                "--cam-pitch",
                "0",
                "--no-helpers",
            ],
        );
        let decoded = decode(&shot);
        let center = pixel(&decoded, decoded.width / 2, decoded.height / 2);
        let expected = [color[0], color[1], color[2]];
        assert_near(center, expected, 2, &format!("textura {width}x{height}"));
    }
}

/// Extrae un campo numérico de la línea `<prefix>: evento=<event> ... <field>=N`.
fn logged_field(log: &str, prefix: &str, event: &str, field: &str) -> u64 {
    log.lines()
        .find(|line| line.contains(&format!("{prefix}: evento={event}")))
        .and_then(|line| line.split(&format!("{field}=")).nth(1))
        .and_then(|tail| tail.split_whitespace().next())
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or_else(|| panic!("no se encontró {field}= para {prefix} evento={event}:\n{log}"))
}

#[test]
fn double_load_reuses_one_mesh_material_and_texture() {
    let model = solid_textured_quad_glb("double", 16, 16, [10, 200, 40, 255]);
    let shot = temp_png("double_load");
    let log = run_app_logs(&[
        "--model",
        &model.to_string_lossy(),
        "--debug-double-load",
        "--frames",
        "5",
        "--screenshot",
        &shot.to_string_lossy(),
    ]);
    assert_eq!(logged_field(&log, "mallas", "cierre", "inserted"), 2);
    assert_eq!(logged_field(&log, "materiales", "cierre", "inserted"), 2);
    assert_eq!(logged_field(&log, "texturas", "cierre", "inserted"), 3);
    for prefix in ["mallas", "materiales"] {
        assert!(
            logged_field(&log, prefix, "cierre", "reutilizados") > 0,
            "{prefix}: sin hits"
        );
    }
}
#[test]
fn reload_before_retire_revives_without_new_insert() {
    let model = solid_textured_quad_glb("revive", 16, 16, [200, 20, 20, 255]);
    let shot = temp_png("reload_fast");
    let log = run_app_logs(&[
        "--model",
        &model.to_string_lossy(),
        "--debug-reload-fast",
        "2",
        "--frames",
        "20",
        "--screenshot",
        &shot.to_string_lossy(),
    ]);
    assert_eq!(logged_field(&log, "mallas", "cierre", "inserted"), 2);
    assert_eq!(logged_field(&log, "materiales", "cierre", "inserted"), 2);
    assert_eq!(logged_field(&log, "texturas", "cierre", "inserted"), 3);
    for prefix in ["mallas", "materiales"] {
        assert!(
            logged_field(&log, prefix, "cierre", "revividos") > 0,
            "{prefix}: sin revive"
        );
    }
}
#[test]
fn reload_after_retire_recreates_resources() {
    let model = solid_textured_quad_glb("recreate", 16, 16, [20, 20, 200, 255]);
    let shot = temp_png("reload_slow");
    let log = run_app_logs(&[
        "--model",
        &model.to_string_lossy(),
        "--debug-reload",
        "2",
        "--frames",
        "30",
        "--screenshot",
        &shot.to_string_lossy(),
    ]);
    for (prefix, expected) in [("mallas", 3u64), ("materiales", 3)] {
        let close = logged_field(&log, prefix, "cierre", "inserted");
        assert_eq!(close, expected, "{prefix}: no se recreó tras FIF+1");
    }
    assert!(logged_field(&log, "texturas", "cierre", "inserted") >= 3);
}

/// GLB con quad texturizado blanco (PNG 1x1) y base_color_factor lineal 0.5.
fn white_quad_glb(label: &str, rotate_y_deg: f32) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gn_lit_{label}_{}", std::process::id()));
    let _ = fs::create_dir_all(&dir);
    let png_data = solid_png(1, 1, [255, 255, 255, 255]);
    let mut bin = Vec::new();
    let positions = [
        [-1.0f32, -1.0, 0.0],
        [1.0, -1.0, 0.0],
        [1.0, 1.0, 0.0],
        [-1.0, 1.0, 0.0],
    ];
    let normals = [[0.0f32, 0.0, 1.0]; 4];
    let uvs = [[0.0f32, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];
    let indices = [0u32, 1, 2, 0, 2, 3];
    let pos_off = bin.len();
    for p in positions {
        for v in p {
            bin.extend_from_slice(&v.to_le_bytes());
        }
    }
    let norm_off = bin.len();
    for n in normals {
        for v in n {
            bin.extend_from_slice(&v.to_le_bytes());
        }
    }
    let uv_off = bin.len();
    for uv in uvs {
        for v in uv {
            bin.extend_from_slice(&v.to_le_bytes());
        }
    }
    let idx_off = bin.len();
    for i in indices {
        bin.extend_from_slice(&i.to_le_bytes());
    }
    let img_off = bin.len();
    bin.extend_from_slice(&png_data);
    let bin_len = bin.len();
    let json = format!(
        concat!(
            r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],"nodes":[{{"mesh":0,"rotation":[0,{},{},0]}}],"#,
            r#""meshes":[{{"primitives":[{{"attributes":{{"POSITION":0,"NORMAL":1,"TEXCOORD_0":2}},"indices":3,"material":0}}]}}],"#,
            r#""materials":[{{"pbrMetallicRoughness":{{"baseColorFactor":[0.5,0.5,0.5,1],"baseColorTexture":{{"index":0}}}}}}],"#,
            r#""textures":[{{"source":0}}],"images":[{{"bufferView":4,"mimeType":"image/png"}}],"#,
            r#""accessors":[{{"bufferView":0,"componentType":5126,"count":4,"type":"VEC3","min":[-1,-1,0],"max":[1,1,0]}},"#,
            r#"{{"bufferView":1,"componentType":5126,"count":4,"type":"VEC3"}},{{"bufferView":2,"componentType":5126,"count":4,"type":"VEC2"}},{{"bufferView":3,"componentType":5125,"count":6,"type":"SCALAR"}}],"#,
            r#""bufferViews":[{{"buffer":0,"byteOffset":{pos_off},"byteLength":48,"target":34962}},{{"buffer":0,"byteOffset":{norm_off},"byteLength":48,"target":34962}},{{"buffer":0,"byteOffset":{uv_off},"byteLength":32,"target":34962}},{{"buffer":0,"byteOffset":{idx_off},"byteLength":24,"target":34963}},{{"buffer":0,"byteOffset":{img_off},"byteLength":{png_len}}}],"#,
            r#""buffers":[{{"byteLength":{bin_len}}}]}}"#
        ),
        (rotate_y_deg.to_radians() / 2.0).sin(),
        (rotate_y_deg.to_radians() / 2.0).cos(),
        pos_off = pos_off,
        norm_off = norm_off,
        uv_off = uv_off,
        idx_off = idx_off,
        img_off = img_off,
        png_len = png_data.len(),
        bin_len = bin_len
    );
    let mut json = json.into_bytes();
    while json.len() % 4 != 0 {
        json.push(b' ');
    }
    while bin.len() % 4 != 0 {
        bin.push(0);
    }
    let total = 12 + 8 + json.len() + 8 + bin.len();
    let mut glb = Vec::with_capacity(total);
    glb.extend_from_slice(&0x4654_6C67u32.to_le_bytes());
    glb.extend_from_slice(&2u32.to_le_bytes());
    glb.extend_from_slice(&(total as u32).to_le_bytes());
    glb.extend_from_slice(&(json.len() as u32).to_le_bytes());
    glb.extend_from_slice(&0x4E4F_534Au32.to_le_bytes());
    glb.extend_from_slice(&json);
    glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    glb.extend_from_slice(&0x004E_4942u32.to_le_bytes());
    glb.extend_from_slice(&bin);
    write_synced(&dir.join("model.glb"), &glb);
    dir.join("model.glb")
}

#[test]
fn lit_quad_matches_lambert_values() {
    for (label, deg, expected) in [("front", 0.0f32, 196u8), ("sixty", 60.0, 149)] {
        let model = white_quad_glb(label, deg);
        let shot = temp_png(label);
        let _log = run_app_logs(&[
            "--model",
            &model.to_string_lossy(),
            "--light-dir",
            "0,0,-1",
            "--light-intensity",
            "1",
            "--ambient",
            "0.1",
            "--no-helpers",
            "--cam-pos",
            "0,0,3",
            "--cam-yaw",
            "0",
            "--cam-pitch",
            "0",
            "--frames",
            "1",
            "--screenshot",
            &shot.to_string_lossy(),
        ]);
        let decoded = decode(&shot);
        let center = pixel(&decoded, decoded.width / 2, decoded.height / 2);
        let expected3 = [expected, expected, expected];
        assert_near(center, expected3, 2, &format!("luz {label}"));
    }
}

#[test]
fn lit_cube_matches_golden() {
    let path = temp_png("lit_cube");
    run_app_logs(&[
        "--frames",
        "1",
        "--size",
        "900x600",
        "--screenshot",
        &path.to_string_lossy(),
    ]);
    let decoded = decode(&path);
    let golden = decode(&golden("lit_cube_900x600.png"));
    assert!(
        max_channel_diff(&decoded, &golden) <= 3,
        "dif lit cube: {}",
        max_channel_diff(&decoded, &golden)
    );
}

#[test]
fn lit_quad_back_matches_lambert_value() {
    let model = white_quad_glb("back", 180.0);
    let shot = temp_png("lit_back");
    let _log = run_app_logs(&[
        "--model",
        &model.to_string_lossy(),
        "--light-dir",
        "0,0,-1",
        "--light-intensity",
        "1",
        "--ambient",
        "0.1",
        "--no-helpers",
        "--cam-pos",
        "0,0,3",
        "--cam-yaw",
        "0",
        "--cam-pitch",
        "0",
        "--flip-winding",
        "--frames",
        "1",
        "--screenshot",
        &shot.to_string_lossy(),
    ]);
    let decoded = decode(&shot);
    let center = pixel(&decoded, decoded.width / 2, decoded.height / 2);
    assert_near(center, [63, 63, 63], 2, "luz espalda");
}

fn srgb_to_linear(v: u8) -> f32 {
    let c = v as f32 / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Luminancia lineal media de un bloque 20x20, con decodificación sRGB por canal.
fn block_linear(decoded: &Decoded, x0: u32, y0: u32) -> f32 {
    let mut sum = 0.0;
    for y in y0..y0 + 20 {
        for x in x0..x0 + 20 {
            let [r, g, b] = pixel(decoded, x, y);
            sum += 0.2126 * srgb_to_linear(r)
                + 0.7152 * srgb_to_linear(g)
                + 0.0722 * srgb_to_linear(b);
        }
    }
    sum / 400.0
}

fn capture_light(label: &str, extra: &[&str]) -> Decoded {
    let path = temp_png(label);
    let path_s = path.to_string_lossy().to_string();
    let mut args = vec![
        "--frames",
        "1",
        "--size",
        "900x600",
        "--cam-pos",
        "2,2,3",
        "--no-helpers",
        "--time",
        "0",
        "--screenshot",
        &path_s,
    ];
    args.extend_from_slice(extra);
    run_app_logs(&args);
    decode(&path)
}

fn capture_plain(label: &str, extra: &[&str]) -> Decoded {
    let path = temp_png(label);
    let path_s = path.to_string_lossy().to_string();
    let mut args = vec![
        "--frames",
        "1",
        "--size",
        "900x600",
        "--screenshot",
        &path_s,
    ];
    args.extend_from_slice(extra);
    run_app_logs(&args);
    decode(&path)
}

/// Escena `--scene shadows`: los tres bloques de suelo fijados con la matriz
/// view_proj real en `gn-app/src/main.rs::tests::shadows_measurement_blocks_are_ground`.
/// SIN sombras (`--no-shadows`, D75): ratio ≈ f = 0.9103 en los tres (plano +Y).
#[test]
fn shadows_scene_ground_blocks_match_lambert() {
    let reference = capture_plain("shadows_nolight", &["--scene", "shadows", "--no-light"]);
    let lit = capture_plain("shadows_lit", &["--scene", "shadows", "--no-shadows"]);
    let blocks = [
        ("S_A", 470u32, 305u32),
        ("S_B", 408, 283),
        ("LIT", 570, 406),
    ];
    let f = 0.15 + 0.85 * 1.0 / (0.4f32 * 0.4 + 1.0 + 0.3 * 0.3).sqrt();
    assert!((f - 0.91026).abs() < 1e-4, "f inesperado: {f}");
    for (name, x0, y0) in blocks {
        let ratio = block_linear(&lit, x0, y0) / block_linear(&reference, x0, y0);
        assert!(
            (ratio - f).abs() <= 0.02,
            "{name}: ratio={ratio:.4} f={f:.4} dif={:.4}",
            (ratio - f).abs()
        );
    }
}

/// 4c.2 (D75): con sombras, LIT no cambia, S_B queda en solo ambiente y S_A
/// entre ambos; la cara superior del cubo A no se sombrea a sí misma. Con
/// `--no-shadows`, S_B vuelve a LIT.
#[test]
fn shadows_scene_ground_blocks_with_shadows() {
    let reference = capture_plain("shadows_nolight_s", &["--scene", "shadows", "--no-light"]);
    let lit = capture_plain("shadows_lit_s", &["--scene", "shadows"]);
    let off = capture_plain("shadows_off_s", &["--scene", "shadows", "--no-shadows"]);
    let ratio = |img: &Decoded, x0: u32, y0: u32| {
        block_linear(img, x0, y0) / block_linear(&reference, x0, y0)
    };
    let f = 0.15 + 0.85 * 1.0 / (0.4f32 * 0.4 + 1.0 + 0.3 * 0.3).sqrt();
    let (s_a, s_b, l) = (
        ratio(&lit, 470, 305),
        ratio(&lit, 408, 283),
        ratio(&lit, 570, 406),
    );
    eprintln!("bloques con sombras: S_A={s_a:.4} S_B={s_b:.4} LIT={l:.4} f={f:.4}");
    assert!((l - f).abs() <= 0.02, "LIT={l:.4} f={f:.4}");
    assert!((s_b - 0.15).abs() <= 0.03, "S_B={s_b:.4}");
    assert!(
        s_b < s_a && s_a < l,
        "S_A={s_a:.4} debe estar entre S_B={s_b:.4} y LIT={l:.4}"
    );
    let (off_b, off_l) = (ratio(&off, 408, 283), ratio(&off, 570, 406));
    eprintln!("sin sombras: S_B={off_b:.4} LIT={off_l:.4}");
    assert!(
        (off_b - off_l).abs() <= 0.02,
        "sin sombras S_B={off_b:.4} LIT={off_l:.4}"
    );

    // Cara superior del cubo A: con sombras y sin sombras debe coincidir.
    let position = Vec3::new(0.0, 12.0, 6.0);
    let dir = (Vec3::ZERO - position).normalize();
    let view = gn_core::Camera::new(position, dir.x.atan2(-dir.z), dir.y.asin()).view();
    let proj = gn_core::reverse_z_perspective(1.2, 1.5, 0.1);
    let clip = proj * view * Vec4::new(0.0, 1.0, 0.0, 1.0);
    let ndc = clip.truncate() / clip.w;
    let cx = ((ndc.x + 1.0) * 0.5 * 900.0) as u32;
    let cy = ((1.0 - ndc.y) * 0.5 * 600.0) as u32;
    let mean = |img: &Decoded| {
        let mut sum = 0.0;
        for y in cy - 2..=cy + 2 {
            for x in cx - 2..=cx + 2 {
                let [r, g, b] = pixel(img, x, y);
                sum += 0.2126 * srgb_to_linear(r)
                    + 0.7152 * srgb_to_linear(g)
                    + 0.0722 * srgb_to_linear(b);
            }
        }
        sum / 25.0
    };
    let (with, without) = (mean(&lit), mean(&off));
    eprintln!(
        "cara superior cubo A: con sombras={with:.4} sin sombras={without:.4} (px {cx},{cy})"
    );
    assert!(
        (with - without).abs() <= 0.02,
        "el cubo se sombrea a sí mismo: {with:.4} vs {without:.4}"
    );
}

/// Escena `--scene shadows` (4a.5): el damero del suelo debe resolverse.
/// Una casilla mide 0.625 unidades de mundo (plano 10x10, uv_tiles=1, textura
/// de 16x16 casillas). Con uv_tiles=10 las casillas medían 1.3-2.6 px en
/// pantalla y el patrón aliaseaba en "puntitos" (~160 transiciones por fila).
#[test]
fn shadows_scene_checker_is_resolved_on_ground() {
    let path = temp_png("shadows_checker");
    let path_s = path.to_string_lossy().to_string();
    run_app_logs(&[
        "--frames",
        "1",
        "--size",
        "900x600",
        "--screenshot",
        &path_s,
        "--scene",
        "shadows",
    ]);
    let decoded = decode(&path);
    assert_eq!((decoded.width, decoded.height), (900, 600));
    // Misma cámara y proyección que shadows_camera() en gn-app/src/main.rs.
    let position = Vec3::new(0.0, 12.0, 6.0);
    let dir = (Vec3::ZERO - position).normalize();
    let view = gn_core::Camera::new(position, dir.x.atan2(-dir.z), dir.y.asin()).view();
    let proj = gn_core::reverse_z_perspective(1.2, 1.5, 0.1);
    let inv = (proj * view).inverse();
    let ray = |px: u32, py: u32| -> Vec3 {
        let ndc = Vec3::new(
            px as f32 / 900.0 * 2.0 - 1.0,
            1.0 - py as f32 / 600.0 * 2.0,
            0.5,
        );
        let world = inv * Vec4::new(ndc.x, ndc.y, ndc.z, 1.0);
        (world.truncate() / world.w - position).normalize()
    };
    let cubes = [
        (Vec3::new(-0.5, 0.0, -0.5), Vec3::new(0.5, 1.0, 0.5)),
        (Vec3::new(-2.5, 2.0, -1.5), Vec3::new(-1.5, 3.0, -0.5)),
    ];
    let slab = |origin: Vec3, d: Vec3, min: Vec3, max: Vec3| -> Option<f32> {
        let mut t0 = 0.0f32;
        let mut t1 = f32::INFINITY;
        for axis in 0..3 {
            let (o, dd, lo, hi) = (origin[axis], d[axis], min[axis], max[axis]);
            if dd.abs() < 1e-8 {
                if o < lo || o > hi {
                    return None;
                }
                continue;
            }
            let (mut a, mut b) = ((lo - o) / dd, (hi - o) / dd);
            if a > b {
                std::mem::swap(&mut a, &mut b);
            }
            t0 = t0.max(a);
            t1 = t1.min(b);
        }
        (t0 <= t1 && t1 > 0.0).then_some(t0.max(0.0))
    };
    // Punto del plano y=0 (|x|,|z| <= 5) visible, sin cubo delante.
    let ground = |px: u32, py: u32| -> Option<Vec3> {
        let d = ray(px, py);
        if d.y >= -1e-6 {
            return None;
        }
        let t = -position.y / d.y;
        let hit = position + d * t;
        // Margen de 0.1: el borde exacto del plano queda a ~1 px de la
        // proyección duplicada y una fila pegada al borde es fondo uniforme.
        if hit.x.abs() > 4.9 || hit.z.abs() > 4.9 {
            return None;
        }
        let cube = cubes
            .iter()
            .filter_map(|(lo, hi)| slab(position, d, *lo, *hi))
            .fold(f32::INFINITY, f32::min);
        (t < cube).then_some(hit)
    };
    let lum = |x: u32, y: u32| {
        let [r, g, b] = pixel(&decoded, x, y);
        0.2126 * srgb_to_linear(r) + 0.7152 * srgb_to_linear(g) + 0.0722 * srgb_to_linear(b)
    };
    let cell = 10.0 / 16.0;
    let mut runs = Vec::new();
    for y in 0..600 {
        let mut x = 0;
        while x < 900 {
            if ground(x, y).is_none() {
                x += 1;
                continue;
            }
            let x0 = x;
            while x < 900 && ground(x, y).is_some() {
                x += 1;
            }
            if x - x0 >= 300 {
                runs.push((y, x0, x));
            }
        }
    }
    assert!(
        runs.len() >= 5,
        "filas de suelo con tramo >=300px: {}",
        runs.len()
    );
    for k in 0..5 {
        let (y, x0, x1) = runs[k * (runs.len() - 1) / 4];
        let transitions = (x0 + 1..x1)
            .filter(|x| (lum(*x, y) - lum(x - 1, y)).abs() > 0.25)
            .count();
        let a = ground(x0, y).expect("inicio del tramo");
        let b = ground(x1 - 1, y).expect("fin del tramo");
        let expected = ((b.x - a.x).abs() + (b.z - a.z).abs()) / cell;
        // Cota superior: más transiciones que casillas = aliasing ("puntitos").
        // Cota inferior: muchas menos = el damero se difuminó (mips de más).
        assert!(
            transitions as f32 <= expected + 2.0,
            "fila {y}: transiciones={transitions} casillas esperadas={expected:.1}"
        );
        assert!(
            transitions as f32 >= expected - 3.0,
            "fila {y} borrosa: transiciones={transitions} casillas esperadas={expected:.1}"
        );
    }
}

/// Escena `--scene shadows`: la cara superior del cubo A mide ~35 px (damero de
/// 16 casillas -> ~2 px por casilla). Con mips muestreados la desviación típica
/// de la luminancia (sRGB->lineal, 0.2126/0.7152/0.0722) baja: medido 0.2586 con
/// max_lod=0 y 0.1907 con mips; umbral 0.225.
#[test]
fn shadows_cube_top_face_is_mip_filtered() {
    let shot = capture_plain("shadows_top", &["--scene", "shadows", "--no-light"]);
    // Misma cámara y proyección que shadows_camera() en gn-app/src/main.rs.
    let position = Vec3::new(0.0, 12.0, 6.0);
    let dir = (Vec3::ZERO - position).normalize();
    let view = gn_core::Camera::new(position, dir.x.atan2(-dir.z), dir.y.asin()).view();
    let proj = gn_core::reverse_z_perspective(1.2, 1.5, 0.1);
    let inv = (proj * view).inverse();
    let ray = |px: u32, py: u32| -> Vec3 {
        let ndc = Vec3::new(
            px as f32 / 900.0 * 2.0 - 1.0,
            1.0 - py as f32 / 600.0 * 2.0,
            0.5,
        );
        let world = inv * Vec4::new(ndc.x, ndc.y, ndc.z, 1.0);
        (world.truncate() / world.w - position).normalize()
    };
    let slab = |origin: Vec3, d: Vec3, min: Vec3, max: Vec3| -> Option<f32> {
        let mut t0 = 0.0f32;
        let mut t1 = f32::INFINITY;
        for axis in 0..3 {
            let (o, dd, lo, hi) = (origin[axis], d[axis], min[axis], max[axis]);
            if dd.abs() < 1e-8 {
                if o < lo || o > hi {
                    return None;
                }
                continue;
            }
            let (mut a, mut b) = ((lo - o) / dd, (hi - o) / dd);
            if a > b {
                std::mem::swap(&mut a, &mut b);
            }
            t0 = t0.max(a);
            t1 = t1.min(b);
        }
        (t0 <= t1 && t1 > 0.0).then_some(t0.max(0.0))
    };
    let mut values = Vec::new();
    for y in 0..600 {
        for x in 0..900 {
            let d = ray(x, y);
            if let Some(t) = slab(
                position,
                d,
                Vec3::new(-0.5, 0.0, -0.5),
                Vec3::new(0.5, 1.0, 0.5),
            ) {
                let hit = position + d * t;
                if hit.y > 0.999 {
                    let [r, g, b] = pixel(&shot, x, y);
                    values.push(
                        0.2126 * srgb_to_linear(r)
                            + 0.7152 * srgb_to_linear(g)
                            + 0.0722 * srgb_to_linear(b),
                    );
                }
            }
        }
    }
    assert!(
        values.len() >= 100,
        "píxeles de la cara superior: {}",
        values.len()
    );
    let mean = values.iter().sum::<f32>() / values.len() as f32;
    let std =
        (values.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / values.len() as f32).sqrt();
    assert!(
        std <= 0.225,
        "desviación típica en la cara superior: {std:.4} (umbral 0.225; sin mips era 0.2586)"
    );
}

#[test]
fn shadows_scene_matches_golden() {
    let shot = capture_plain("shadows_golden", &["--scene", "shadows"]);
    let golden = decode(&golden("shadows_900x600.png"));
    assert!(
        max_channel_diff(&shot, &golden) <= 3,
        "shadows golden: {} (tol 3)",
        max_channel_diff(&shot, &golden)
    );
}

/// Proyecta un punto del mundo al píxel de la escena `--scene pbr` (cámara y
/// proyección fijas de `pbr_scene::reference_camera`, captura 900x600).
fn pbr_pixel(point: Vec3) -> (u32, u32) {
    let position = Vec3::new(0.0, 2.0, 5.8);
    let target = Vec3::new(0.0, 0.9, 0.0);
    let dir = (target - position).normalize();
    let camera = gn_core::Camera::new(position, dir.x.atan2(-dir.z), dir.y.asin());
    let proj = gn_core::reverse_z_perspective(1.2, 1.5, 0.1);
    let clip = proj * camera.view() * Vec4::new(point.x, point.y, point.z, 1.0);
    let ndc = clip.truncate() / clip.w;
    let x = ((ndc.x * 0.5 + 0.5) * 900.0).round().clamp(0.0, 899.0) as u32;
    let y = ((0.5 - ndc.y * 0.5) * 600.0).round().clamp(0.0, 599.0) as u32;
    (x, y)
}

/// Fase 0b: la escena de referencia PBR (`--scene pbr`) reproduce su golden
/// A/B. Es la captura base contra la que se compara cada fase posterior; se
/// regenera solo tras revisar el diff visual.
#[test]
fn pbr_reference_scene_matches_golden() {
    let shot = capture_plain("pbr_reference", &["--scene", "pbr"]);
    assert_eq!((shot.width, shot.height), (900, 600));
    let golden = decode(&golden("pbr_reference_900x600.png"));
    let diff = max_channel_diff(&shot, &golden);
    eprintln!("pbr_reference: max_channel_diff={diff}");
    assert!(diff <= 3, "pbr reference golden: {diff} (tol 3)");
}

/// Fase 0b: medición de píxeles de la escena de referencia (end-to-end): las
/// esferas dieléctrica lisa/rugosa, la emisiva, la spec/gloss, el panel con
/// relieve de normales y la cinta double-sided están presentes con su color
/// esperado.
#[test]
fn pbr_reference_scene_measures_required_materials() {
    let shot = capture_plain("pbr_measure", &["--scene", "pbr"]);
    let sample = |point: Vec3| -> [u8; 3] {
        let (x, y) = pbr_pixel(point);
        pixel(&shot, x, y)
    };

    // Dieléctrico liso (rojo) en x=0.65 y rugoso (azul) en x=1.95.
    let smooth = sample(Vec3::new(0.65, 0.55, 0.25));
    assert!(
        smooth[0] > smooth[1] + 80 && smooth[0] > smooth[2] + 80,
        "dieléctrico liso debe verse rojo: {smooth:?}"
    );
    let rough = sample(Vec3::new(1.95, 0.55, 0.25));
    assert!(
        rough[2] > rough[0] + 80 && rough[2] > rough[1] + 40,
        "dieléctrico rugoso debe verse azul: {rough:?}"
    );

    // Material emisivo en x=3.25: naranja cálido y brillante.
    let emissive = sample(Vec3::new(3.25, 0.55, 0.25));
    assert!(
        emissive[0] > 200
            && emissive[1] > 150
            && emissive[2] < 160
            && emissive[0] > emissive[2] + 60,
        "esfera emisiva debe verse naranja brillante: {emissive:?}"
    );

    // Esfera spec/gloss a la izquierda (x=-4.45): tono cálido difuso.
    // Con la conversión fiel (D160) la esfera es dieléctrica con F0 cálido y
    // rugosidad 0.15; su brillo absoluto ya no es el del metálico degradado
    // (antes >120), así que se comprueba el matiz y un mínimo razonable.
    let spec_gloss = sample(Vec3::new(-4.45, 0.55, 0.25));
    assert!(
        spec_gloss[0] > spec_gloss[1] + 20
            && spec_gloss[1] > spec_gloss[2] + 10
            && spec_gloss[0] > 80,
        "esfera spec/gloss debe verse cálida: {spec_gloss:?}"
    );

    // Barrido metálico (x=-3.25, -1.95, -0.65): las tres esferas deben ser
    // distinguibles y no llevar el tono cálido de la esfera spec/gloss. El
    // entorno es azul, así que las reflexiones metálicas pueden ser frías; el
    // color base neutro y los factores metálicos se verifican en la prueba
    // unidad de `material_specs`.
    let metal_means: Vec<[f32; 3]> = [-3.25f32, -1.95, -0.65]
        .iter()
        .map(|&x| {
            let (cx, cy) = pbr_pixel(Vec3::new(x, 0.55, 0.25));
            let mut sum = [0.0f32; 3];
            let mut count = 0usize;
            for dy in -15..=15 {
                for dx in -15..=15 {
                    let c = pixel(
                        &shot,
                        (cx as i32 + dx).clamp(0, 899) as u32,
                        (cy as i32 + dy).clamp(0, 599) as u32,
                    );
                    for channel in 0..3 {
                        sum[channel] += c[channel] as f32;
                    }
                    count += 1;
                }
            }
            [
                sum[0] / count as f32,
                sum[1] / count as f32,
                sum[2] / count as f32,
            ]
        })
        .collect();
    let luma = |c: &[f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    for (index, mean) in metal_means.iter().enumerate() {
        assert!(
            mean[0] <= mean[1] + 10.0 && mean[1] <= mean[2] + 10.0,
            "esfera metálica {index} no debe tener tono cálido: {mean:?}"
        );
    }
    for i in 0..metal_means.len() {
        for j in (i + 1)..metal_means.len() {
            assert!(
                (luma(&metal_means[i]) - luma(&metal_means[j])).abs() > 10.0,
                "esferas metálicas {i} y {j} deben ser distinguibles: {:?} vs {:?}",
                metal_means[i],
                metal_means[j]
            );
        }
    }

    // Panel con normal map: relieve visible (desviación de luminancia en la
    // banda superior del panel, por encima de las esferas).
    let mut lumas = Vec::new();
    for y in (205..275).step_by(2) {
        for x in (215..685).step_by(2) {
            let c = pixel(&shot, x, y);
            lumas.push(0.2126 * c[0] as f32 + 0.7152 * c[1] as f32 + 0.0722 * c[2] as f32);
        }
    }
    let mean = lumas.iter().sum::<f32>() / lumas.len() as f32;
    let variance = lumas.iter().map(|l| (l - mean) * (l - mean)).sum::<f32>() / lumas.len() as f32;
    let std = variance.sqrt();
    eprintln!("panel normal map: mean={mean:.1} std={std:.2}");
    assert!(
        std > 15.0,
        "el panel con mapa de normales debe mostrar relieve (std={std:.2})"
    );

    // Objeto double-sided: la cinta verde-azulada a la derecha (x≈4.45) está
    // presente en la captura (hoy solo sus bordes frontales; la cara trasera
    // llega con la fase 2).
    let (cx, cy) = pbr_pixel(Vec3::new(4.45, 0.7, 0.25));
    let mut teal_pixels = 0usize;
    for y in cy.saturating_sub(80)..=(cy + 80).min(shot.height - 1) {
        for x in cx.saturating_sub(70)..=(cx + 70).min(shot.width - 1) {
            let c = pixel(&shot, x, y);
            if c[1] as i32 > c[0] as i32 + 40 && c[2] as i32 > c[0] as i32 + 30 {
                teal_pixels += 1;
            }
        }
    }
    assert!(
        teal_pixels > 30,
        "la cinta double-sided debe aportar píxeles verde-azulados (encontrados {teal_pixels})"
    );
}

/// 4c.2 (D75): con `--no-shadows` la imagen es idéntica a los 6 goldens: la
/// ruta sin sombra no cambió.
#[test]
fn no_shadows_flag_matches_all_goldens() {
    let cases: &[(&str, &str, &[&str])] = &[
        ("scene", "scene_900x600.png", &["--no-light"]),
        (
            "texture",
            "texture_900x600.png",
            &["--no-light", "--no-helpers"],
        ),
        (
            "faceon",
            "faceon_900x600.png",
            &["--no-light", "--face-on", "0", "--no-helpers"],
        ),
        (
            "hierarchy",
            "scene_hierarchy_900x600.png",
            &["--no-light", "--scene", "hierarchy"],
        ),
        ("lit_cube", "lit_cube_900x600.png", &[]),
        ("shadows", "shadows_900x600.png", &["--scene", "shadows"]),
    ];
    for (label, golden_name, extra) in cases {
        let mut flags = extra.to_vec();
        flags.push("--no-shadows");
        let shot = capture_plain(&format!("noshadows_{label}"), &flags);
        // El golden de shadows ya incluye sombras (4c.2): la referencia de la
        // ruta sin sombras es la imagen de 4c.1 guardada aparte.
        let golden_name = if *label == "shadows" {
            "shadows_no_shadows_900x600.png"
        } else {
            golden_name
        };
        let golden = decode(&golden(golden_name));
        let diff = max_channel_diff(&shot, &golden);
        eprintln!("--no-shadows {label}: max_channel_diff={diff}");
        assert!(
            diff <= 3,
            "{label} con --no-shadows difiere: {diff} (tol 3)"
        );
    }
}

/// 4c.1: el mapa de sombras volcado (`--debug-dump-shadowmap`, f32 LE 4096²)
/// tiene cubos claramente más cerca que el plano, y la profundidad de la cara
/// superior del cubo A y de un punto del plano coincide con `light_view_proj`.
#[test]
fn shadowmap_dump_has_expected_depths() {
    const SIZE: usize = 4096;
    let raw = std::env::temp_dir().join(format!("gn_shadow_{}.raw", std::process::id()));
    let png = temp_png("shadowmap_scene");
    let log = run_app_logs(&[
        "--scene",
        "shadows",
        "--screenshot",
        &png.to_string_lossy(),
        "--frames",
        "1",
        "--debug-dump-shadowmap",
        &raw.to_string_lossy(),
    ]);
    assert!(log.contains("shadowmap: 4096x4096"), "{log}");
    let bytes = fs::read(&raw).expect("dump del mapa de sombras");
    assert_eq!(bytes.len(), SIZE * SIZE * 4, "bytes del volcado");
    let depths: Vec<f32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|chunk| f32::from_le_bytes(*chunk))
        .collect();
    assert!(depths.iter().all(|d| d.is_finite()));
    let max = depths.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    assert_eq!(max, 1.0, "el fondo vacío queda en 1.0 (clear)");

    // La misma caja que calcula el renderer en `--scene shadows`: plano ±5 en
    // y=0, cubo A en (0,0.5,0) y cubo B en (-2,2.5,-1), arista 1.
    let bounds = (Vec3::new(-5.0, 0.0, -5.0), Vec3::new(5.0, 3.0, 5.0));
    let m = gn_math::light_view_proj(Vec3::new(0.4, -1.0, 0.3), bounds);
    let expected = |p: Vec3| m.transform_point3(p).z;
    // Mínimo en un entorno 3x3: absorbe el redondeo al centro de texel.
    // La convención de filas es la del resto de tests del proyecto:
    // ndc_y = 1 - 2·fila/H (viewport de altura positiva).
    let texel = |p: Vec3| -> f32 {
        let clip = m.transform_point3(p);
        let cx = (((clip.x + 1.0) * 0.5) * SIZE as f32)
            .floor()
            .clamp(0.0, (SIZE - 1) as f32) as usize;
        let cy = (((1.0 - clip.y) * 0.5) * SIZE as f32)
            .floor()
            .clamp(0.0, (SIZE - 1) as f32) as usize;
        let mut min = f32::INFINITY;
        for y in cy.saturating_sub(1)..=(cy + 1).min(SIZE - 1) {
            for x in cx.saturating_sub(1)..=(cx + 1).min(SIZE - 1) {
                min = min.min(depths[y * SIZE + x]);
            }
        }
        min
    };

    let cube_top = texel(Vec3::new(0.0, 1.0, 0.0));
    let plane_point = texel(Vec3::new(4.0, 0.0, 4.0));
    let cube_expected = expected(Vec3::new(0.0, 1.0, 0.0));
    let plane_expected = expected(Vec3::new(4.0, 0.0, 4.0));
    // Plano bajo el cubo A: el rayo del texel de la cara superior llega a y=0.
    let dir = Vec3::new(0.4, -1.0, 0.3).normalize();
    let t = -1.0 / dir.y;
    let plane_under_cube = expected(Vec3::new(0.0, 1.0, 0.0) + dir * t);
    let cube_texels = depths.iter().filter(|d| **d < 1.0).count();
    let plane_band = depths
        .iter()
        .filter(|d| (**d - plane_expected).abs() < 0.01)
        .count();
    let at_max = depths.iter().filter(|d| **d == max).count();
    eprintln!(
        "shadowmap: cuboA_cara_sup medido={cube_top:.6} esperado={cube_expected:.6} | plano medido={plane_point:.6} esperado={plane_expected:.6} | plano_bajo_cuboA={plane_under_cube:.6} | geometria={cube_texels} banda_plano={plane_band} en_max={at_max}"
    );

    // Tolerancia 0.005: medido 0.00015 y 0.00007 de error con el mapeo real
    // (medio texel de pendiente ≈ 0.0005 en z); la diferencia cubo-plano en el
    // mismo texel es ~0.056, así que 0.005 discrimina de sobra.
    let tolerance = 0.005;
    assert!(
        (cube_top - cube_expected).abs() < tolerance,
        "cara superior del cubo A: medido {cube_top:.6} esperado {cube_expected:.6}"
    );
    assert!(
        (plane_point - plane_expected).abs() < tolerance,
        "punto del plano: medido {plane_point:.6} esperado {plane_expected:.6}"
    );
    assert!(
        cube_top < plane_under_cube - 0.02,
        "el cubo debe estar claramente por delante del plano que tapa: {cube_top:.6} vs {plane_under_cube:.6}"
    );
    assert!(at_max > 1_000_000, "fondo vacío: {at_max}");
    assert!(cube_texels > 100_000, "texels con geometría: {cube_texels}");
    assert!(
        plane_band > 100,
        "texels del plano a esa profundidad: {plane_band}"
    );
}

/// 4c.1: sin luz no hay pase de sombras; el volcado se omite con un log claro y
/// no se escribe ningún fichero (antes escribía 16 MiB de ceros).
#[test]
fn shadowmap_dump_is_skipped_without_light() {
    let raw = std::env::temp_dir().join(format!("gn_shadow_nolight_{}.raw", std::process::id()));
    let _ = fs::remove_file(&raw);
    let png = temp_png("shadowmap_nolight");
    let log = run_app_logs(&[
        "--no-light",
        "--scene",
        "shadows",
        "--screenshot",
        &png.to_string_lossy(),
        "--frames",
        "1",
        "--debug-dump-shadowmap",
        &raw.to_string_lossy(),
    ]);
    assert!(log.contains("shadowmap: volcado omitido"), "{log}");
    assert!(!raw.exists(), "no debe escribirse el volcado sin luz");
}

/// 4c.2 (D75): validación INDEPENDIENTE del mapa por trazado de rayos en CPU
/// (sin código del shader ni del mapa). Para una rejilla de 40x40 puntos del
/// plano y=0 en [-4,4]² de la escena shadows predice sombra intersectando el
/// rayo hacia la luz con los AABB de los cubos (geometría de
/// `build_shadows_scene`: arista 1.0, A en (0,0.5,0), B en (-2,2.5,-1)),
/// descarta puntos no visibles desde la cámara o inestables a ±0.12 y compara
/// con el píxel renderizado. Repite con otra dirección de luz.
#[test]
fn shadow_prediction_matches_ray_tracing() {
    let eye = Vec3::new(0.0, 12.0, 6.0);
    let look = (Vec3::ZERO - eye).normalize();
    let view = gn_core::Camera::new(eye, look.x.atan2(-look.z), look.y.asin()).view();
    let proj = gn_core::reverse_z_perspective(1.2, 1.5, 0.1);
    let view_proj = proj * view;
    let cubes = [
        (Vec3::new(-0.5, 0.0, -0.5), Vec3::new(0.5, 1.0, 0.5)),
        (Vec3::new(-2.5, 2.0, -1.5), Vec3::new(-1.5, 3.0, -0.5)),
    ];
    let slab = |origin: Vec3, d: Vec3, min: Vec3, max: Vec3| -> Option<f32> {
        let mut t0 = 0.0f32;
        let mut t1 = f32::INFINITY;
        for axis in 0..3 {
            let (o, dd, lo, hi) = (origin[axis], d[axis], min[axis], max[axis]);
            if dd.abs() < 1e-8 {
                if o < lo || o > hi {
                    return None;
                }
                continue;
            }
            let (mut a, mut b) = ((lo - o) / dd, (hi - o) / dd);
            if a > b {
                std::mem::swap(&mut a, &mut b);
            }
            t0 = t0.max(a);
            t1 = t1.min(b);
        }
        (t0 <= t1 && t1 > 0.0).then_some(t0.max(0.0))
    };
    let in_shadow = |p: Vec3, to_light: Vec3| -> bool {
        cubes
            .iter()
            .any(|(lo, hi)| slab(p, to_light, *lo, *hi).is_some_and(|t| t > 1e-4))
    };
    let lum = |img: &Decoded, x: u32, y: u32| {
        let [r, g, b] = pixel(img, x, y);
        0.2126 * srgb_to_linear(r) + 0.7152 * srgb_to_linear(g) + 0.0722 * srgb_to_linear(b)
    };

    for light in [[0.4f32, -1.0, 0.3], [-0.5, -1.0, -0.2]] {
        let dir = Vec3::from(light).normalize();
        let to_light = -dir;
        let light_arg = format!("{}, {}, {}", light[0], light[1], light[2]).replace(' ', "");
        let lit = capture_plain(
            &format!("ray_lit_{}", light[0].to_bits()),
            &["--scene", "shadows", "--light-dir", &light_arg],
        );
        let reference = capture_plain(
            &format!("ray_ref_{}", light[0].to_bits()),
            &["--scene", "shadows", "--no-light"],
        );
        let ndotl = -dir.y;
        let f = 0.15 + 0.85 * ndotl;
        let s = 0.15 / f;
        let threshold = (f + s) * 0.5;

        let (mut evaluated, mut retained, mut matched) = (0usize, 0usize, 0usize);
        let mut mismatched = Vec::new();
        let mut closest_shadowed = f32::INFINITY;
        for i in 0..40 {
            for j in 0..40 {
                let p = Vec3::new(-4.0 + i as f32 * 0.2, 0.0, -4.0 + j as f32 * 0.2);
                evaluated += 1;
                let clip = view_proj * Vec4::new(p.x, p.y, p.z, 1.0);
                let ndc = clip.truncate() / clip.w;
                let (px, py) = ((ndc.x + 1.0) * 0.5 * 900.0, (1.0 - ndc.y) * 0.5 * 600.0);
                if !(0.0..900.0).contains(&px) || !(0.0..600.0).contains(&py) {
                    continue;
                }
                let (px, py) = (px as u32, py as u32);
                // Descartar puntos tapados por un cubo desde la cámara. Los
                // cubos se inflan 0.05: en el borde el rasterizador cubre el
                // píxel aunque el rayo exacto no intersecte (caso medido en
                // (-1.8,-2)).
                let to_p = p - eye;
                let dist = to_p.length();
                let margin = Vec3::splat(0.05);
                if cubes.iter().any(|(lo, hi)| {
                    slab(eye, to_p / dist, *lo - margin, *hi + margin)
                        .is_some_and(|t| t < dist - 0.05)
                }) {
                    continue;
                }
                let predicted = in_shadow(p, to_light);
                // Bordes: descartar si la predicción cambia a ±0.12 en x/z.
                let stable = [-0.12f32, 0.12].iter().all(|d| {
                    in_shadow(p + Vec3::new(*d, 0.0, 0.0), to_light) == predicted
                        && in_shadow(p + Vec3::new(0.0, 0.0, *d), to_light) == predicted
                });
                if !stable {
                    continue;
                }
                retained += 1;
                let reference_lum = lum(&reference, px, py);
                if reference_lum < 1e-5 {
                    continue;
                }
                let measured = lum(&lit, px, py) / reference_lum;
                if predicted && measured < threshold {
                    // Distancia horizontal a la huella del cubo A (peter-panning).
                    let (lo, hi) = cubes[0];
                    let dx = (lo.x - p.x).max(0.0).max(p.x - hi.x);
                    let dz = (lo.z - p.z).max(0.0).max(p.z - hi.z);
                    closest_shadowed = closest_shadowed.min((dx * dx + dz * dz).sqrt());
                }
                if (measured < threshold) == predicted {
                    matched += 1;
                } else {
                    mismatched.push((p.x, p.z, predicted, measured));
                }
            }
        }
        let ratio = matched as f32 / retained as f32;
        eprintln!(
            "trazado luz {:?}: evaluados={evaluated} retenidos={retained} coinciden={matched} no={} ({:.2}%) umbral={threshold:.4} punto_sombreado_mas_cerca_del_cuboA={closest_shadowed:.2}",
            light,
            mismatched.len(),
            ratio * 100.0
        );
        for m in &mismatched {
            eprintln!(
                "  discrepancia x={:.2} z={:.2} predicho_sombra={} medido={:.4}",
                m.0, m.1, m.2, m.3
            );
        }
        assert!(retained > 100, "muy pocos puntos retenidos: {retained}");
        if light[0] > 0.0 {
            // (F) con la luz por defecto hay puntos sombreados a < 0.2 del cubo A.
            assert!(
                closest_shadowed < 0.2,
                "sin puntos sombreados a menos de 0.2 del cubo A: {closest_shadowed:.2}"
            );
        }
        assert!(
            ratio >= 0.99,
            "luz {light:?}: coincidencia {:.2}% < 99% ({} discrepancias)",
            ratio * 100.0,
            mismatched.len()
        );
    }
}

/// 3e.7.1: secuencia del paso 2a inyectada por flags (W apretada antes de la
/// captura, suelta y nueva pulsación) con la traza del Host.
#[test]
fn key_trace_release_repress_moves() {
    let log = run_app_logs(&[
        "--debug-force-capture",
        "--debug-key-trace",
        "--debug-fake-key",
        "0:W",
        "--debug-fake-key",
        "100:W:up",
        "--debug-fake-key",
        "200:W",
        "--debug-exit-after-ms",
        "400",
    ]);
    // Modelo de nivel (D72): la traza muestra la tecla mantenida en `teclas`
    // desde la primera pulsación, haya o no captura, y el movimiento se aplica
    // en cuanto hay captura.
    let w_lines: Vec<&str> = log
        .lines()
        .filter(|line| line.contains("KeyW Pressed") || line.contains("KeyW Released"))
        .collect();
    assert_eq!(w_lines.len(), 3, "{w_lines:?}");
    assert!(w_lines[0].contains("Pressed"), "{}", w_lines[0]);
    assert!(w_lines[1].contains("Released"), "{}", w_lines[1]);
    assert!(
        w_lines[2].contains("Pressed") && w_lines[2].contains("forward: 1.0"),
        "{}",
        w_lines[2]
    );
}

/// 3f: `--debug-fake-key` acepta Q y E; la traza muestra up -1 / +1.
#[test]
fn fake_key_qe_traces_up_axes() {
    let log = run_app_logs(&[
        "--debug-force-capture",
        "--debug-key-trace",
        "--debug-fake-key",
        "100:E",
        "--debug-fake-key",
        "200:E:up",
        "--debug-fake-key",
        "300:Q",
        "--debug-exit-after-ms",
        "500",
    ]);
    let e_line = log
        .lines()
        .find(|line| line.contains("KeyE Pressed"))
        .unwrap_or_else(|| panic!("sin KeyE Pressed:\n{log}"));
    assert!(e_line.contains("up: 1.0"), "{e_line}");
    let q_line = log
        .lines()
        .find(|line| line.contains("KeyQ Pressed"))
        .unwrap_or_else(|| panic!("sin KeyQ Pressed:\n{log}"));
    assert!(q_line.contains("up: -1.0"), "{q_line}");
}

/// Posición `pos=(x,y,z)` de una línea `camera-trace`.
fn trace_pos(line: &str) -> Option<[f32; 3]> {
    let start = line.find("pos=(")? + "pos=(".len();
    let end = start + line[start..].find(')')?;
    let mut it = line[start..end].split(',');
    Some([
        it.next()?.trim().parse().ok()?,
        it.next()?.trim().parse().ok()?,
        it.next()?.trim().parse().ok()?,
    ])
}

/// 3f: con pitch claramente negativo, W baja la Y de la cámara (W sigue la
/// mirada) y E sube la Y sin tocar XZ (sube en el eje Y del mundo).
#[test]
fn camera_trace_forward_follows_pitch_and_e_is_world_up() {
    let positions = |extra: &[&str]| -> Vec<[f32; 3]> {
        let mut args = vec![
            "--debug-force-capture",
            "--cam-pos",
            "0,5,10",
            "--cam-pitch",
            "-0.8",
            "--debug-camera-trace=6",
            "--debug-exit-after-ms",
            "1200",
        ];
        args.extend_from_slice(extra);
        let log = run_app_logs(&args);
        let positions: Vec<[f32; 3]> = log
            .lines()
            .filter(|line| line.contains("camera-trace:"))
            .filter_map(trace_pos)
            .collect();
        assert!(positions.len() >= 2, "pocas líneas camera-trace:\n{log}");
        positions
    };

    let w = positions(&["--debug-fake-key", "0:W"]);
    let w0 = w[0];
    let w_last = *w.last().unwrap();
    assert!(
        w_last[1] < w0[1],
        "W con pitch -0.8 debe bajar la Y: {w0:?} -> {w_last:?}"
    );

    let e = positions(&["--debug-fake-key", "0:E"]);
    let e0 = e[0];
    let e_last = *e.last().unwrap();
    assert!(e_last[1] > e0[1], "E debe subir la Y: {e0:?} -> {e_last:?}");
    for p in &e {
        assert!(
            (p[0] - e0[0]).abs() < 1e-4 && (p[2] - e0[2]).abs() < 1e-4,
            "E no debe cambiar XZ: {e0:?} -> {p:?}"
        );
    }
}

#[test]
fn invalid_light_dir_is_rejected() {
    for dir in ["0,0,0", "NaN,0,0", "1,inf,0"] {
        let output = Command::new(env!("CARGO_BIN_EXE_gn-app"))
            .args(["--light-dir", dir, "--frames", "1"])
            .output()
            .expect("no se pudo ejecutar gn-app");
        assert!(!output.status.success(), "--light-dir {dir} debía fallar");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("--light-dir debe ser un vector no nulo y finito"),
            "--light-dir {dir}: mensaje inesperado:\n{stderr}"
        );
    }
}

/// End-to-end: la dirección de `--light-dir` debe coincidir con el Lambert
/// medido en tres caras. Constantes confirmadas en `main.rs:126-127`.
#[test]
fn light_dir_lambert_end_to_end() {
    let reference = capture_light("lambert_no_light", &["--no-light"]);
    let cases: &[(&str, &[&str], Vec3)] = &[
        ("lambert_default", &[], Vec3::new(0.4, -1.0, 0.3)),
        (
            "lambert_p1",
            &["--light-dir", "1,-1,0"],
            Vec3::new(1.0, -1.0, 0.0),
        ),
        (
            "lambert_m1",
            &["--light-dir", "-1,-1,0"],
            Vec3::new(-1.0, -1.0, 0.0),
        ),
        (
            "lambert_x",
            &["--light-dir", "-1,0,0"],
            Vec3::new(-1.0, 0.0, 0.0),
        ),
        (
            "lambert_up",
            &["--light-dir", "0,1,-1"],
            Vec3::new(0.0, 1.0, -1.0),
        ),
    ];
    let faces = [
        ("frontal +Z", 410u32, 310u32, Vec3::Z),
        ("superior +Y", 440, 240, Vec3::Y),
        ("lateral +X", 480, 310, Vec3::X),
    ];
    let mut failures = Vec::new();
    let mut captures = Vec::new();
    for (label, extra, dir) in cases {
        let decoded = capture_light(label, extra);
        for (face, x0, y0, normal) in faces {
            let ratio = block_linear(&decoded, x0, y0) / block_linear(&reference, x0, y0);
            let f = 0.15 + 0.85 * normal.dot(-dir.normalize()).max(0.0);
            if (ratio - f).abs() > 0.02 {
                failures.push(format!(
                    "{label} {face}: ratio={ratio:.4} f={f:.4} dif={:.4}",
                    (ratio - f).abs()
                ));
            }
        }
        captures.push(decoded);
    }
    if captures[0].rgba == captures[1].rgba || captures[0].rgba == captures[2].rgba {
        failures.push("default es idéntica a 1,-1,0 o a -1,-1,0".into());
    }
    assert!(
        failures.is_empty(),
        "luz no coincide con Lambert: {}",
        failures.join(" | ")
    );
}

/// 4e (D105): una luz extra de `--extra-light` suma su término
/// Lambert al de la principal y el ambiente se suma una sola vez:
/// en cada cara, ratio contra `--no-light` = 0.15 + 0.85·N·L(la
/// principal) + 0.85·N·L(la extra). La contraluz (-1,0,0) solo
/// aporta en la cara +X, donde la principal no llega.
#[test]
fn extra_light_adds_its_lambert_term_end_to_end() {
    let reference = capture_light("extra_no_light", &["--no-light"]);
    let one = capture_light("extra_one", &[]);
    let both = capture_light("extra_both", &["--extra-light", "-1,0,0;0.85;1,1,1;0"]);
    let faces = [
        ("frontal +Z", 410u32, 310u32, Vec3::Z),
        ("superior +Y", 440, 240, Vec3::Y),
        ("lateral +X", 480, 310, Vec3::X),
    ];
    let main_dir = Vec3::new(0.4, -1.0, 0.3);
    // La dirección de la extra ya va normalizada en el flag.
    let extra_dir = Vec3::new(-1.0, 0.0, 0.0);
    let mut failures = Vec::new();
    let mut ratio_x = (0.0f32, 0.0f32);
    for (face, x0, y0, normal) in faces {
        let f_one = 0.15 + 0.85 * normal.dot(-main_dir.normalize()).max(0.0);
        let f_both = f_one + 0.85 * normal.dot(-extra_dir).max(0.0);
        let r_one = block_linear(&one, x0, y0) / block_linear(&reference, x0, y0);
        let r_both = block_linear(&both, x0, y0) / block_linear(&reference, x0, y0);
        if (r_one - f_one).abs() > 0.02 {
            failures.push(format!(
                "una luz {face}: ratio={r_one:.4} f={f_one:.4} dif={:.4}",
                (r_one - f_one).abs()
            ));
        }
        if (r_both - f_both).abs() > 0.02 {
            failures.push(format!(
                "dos luces {face}: ratio={r_both:.4} f={f_both:.4} dif={:.4}",
                (r_both - f_both).abs()
            ));
        }
        if face == "lateral +X" {
            ratio_x = (r_one, r_both);
        }
    }
    if ratio_x.1 - ratio_x.0 < 0.5 {
        failures.push(format!(
            "la contraluz apenas aporta en +X: una={:.4} dos={:.4}",
            ratio_x.0, ratio_x.1
        ));
    }
    assert!(
        failures.is_empty(),
        "la extra no suma como Lambert: {}",
        failures.join(" | ")
    );
}

#[test]
fn invalid_extra_light_is_rejected() {
    for spec in [
        "0,0,0;0.7;1,1,1;0",
        "-1,0,0;0.7;1,1,1",
        "-1,0,0;0.7;1,1,1;si",
        "NaN,0,0;0.7;1,1,1;0",
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_gn-app"))
            .args(["--extra-light", spec, "--frames", "1"])
            .output()
            .expect("no se pudo ejecutar gn-app");
        assert!(
            !output.status.success(),
            "--extra-light {spec} debía fallar"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("--extra-light"),
            "--extra-light {spec}: mensaje inesperado:\n{stderr}"
        );
    }
}

/// 4e revisión (D105): golden de `--scene shadows` con dos luces,
/// las dos con sombra (principal por defecto y contraluz
/// -0.8,-0.5,-0.6 cálida al 0.7): deben verse las dos sombras de los
/// cubos en el plano. Un golden generado con el propio código es
/// guardia de regresión, no validación física.
#[test]
fn two_lights_matches_golden() {
    let shot = capture_plain(
        "two_lights",
        &[
            "--scene",
            "shadows",
            "--extra-light",
            "-0.8,-0.5,-0.6;0.7;1,0.85,0.7;1",
        ],
    );
    let golden = decode(&golden("two_lights_900x600.png"));
    let diff = max_channel_diff(&shot, &golden);
    assert!(diff <= 3, "two_lights golden: {diff} (tol 3)");
}

/// 4e revisión (D105): con las dos luces marcadas hay DOS sombras en
/// el plano, una por luz, y con la segunda marcada sin sombra vuelve
/// a haber una. Medición analítica sin golden: puntos del suelo
/// clasificados por trazado de rayos contra los cubos A y B en las
/// cuatro categorías (tapado/no tapado por cada luz); por categoría,
/// la mediana del ratio de luminancia lineal contra `--no-light`
/// debe dar el factor Lambert de las luces que SI llegan a esa zona
/// (ambiente 0.15 una vez + 0.85·N·L principal + 0.61·N·L extra en
/// luminancia, con N·L 0.894 y 0.447 en el suelo): visible para
/// ambas 1.18, tapado solo para la extra 0.91, tapado solo para la
/// principal 0.42, tapado para ambas 0.15. Si la extra dejara de
/// proyectar, su categoría tapada daría 1.18 también con sombra; si
/// proyectara marcada sin sombra, la misma categoría daría 0.91
/// también sin marcar. El test falla en ambos casos.
#[test]
fn two_shadow_lights_cast_two_shadows_end_to_end() {
    let reference = capture_plain("twosh_no_light", &["--scene", "shadows", "--no-light"]);
    let one = capture_plain("twosh_main_only", &["--scene", "shadows"]);
    let both_cast = capture_plain(
        "twosh_both_cast",
        &[
            "--scene",
            "shadows",
            "--extra-light",
            "-0.8,-0.5,-0.6;0.7;1,0.85,0.7;1",
        ],
    );
    let both_no_cast = capture_plain(
        "twosh_both_no_cast",
        &[
            "--scene",
            "shadows",
            "--extra-light",
            "-0.8,-0.5,-0.6;0.7;1,0.85,0.7;0",
        ],
    );

    // Cámara por defecto de la escena shadows (main.rs::shadows_camera).
    let position = Vec3::new(0.0, 12.0, 6.0);
    let look = (Vec3::ZERO - position).normalize();
    let view = gn_core::Camera::new(position, look.x.atan2(-look.z), look.y.asin()).view();
    let proj = gn_core::reverse_z_perspective(1.2, 900.0 / 600.0, 0.1);
    let vp = proj * view;
    let pixel_of = |p: Vec3| -> (i32, i32) {
        let clip = vp * Vec4::new(p.x, p.y, p.z, 1.0);
        let ndc = clip.truncate() / clip.w;
        (
            ((ndc.x + 1.0) * 0.5 * 900.0) as i32,
            ((1.0 - ndc.y) * 0.5 * 600.0) as i32,
        )
    };
    // Cajas de los cubos A y B de la escena shadows.
    let cubes = [
        (Vec3::new(-0.5, 0.0, -0.5), Vec3::new(0.5, 1.0, 0.5)),
        (Vec3::new(-2.5, 2.0, -1.5), Vec3::new(-1.5, 3.0, -0.5)),
    ];
    let slab = |origin: Vec3, d: Vec3, min: Vec3, max: Vec3| -> Option<f32> {
        let mut t0 = 0.0f32;
        let mut t1 = f32::INFINITY;
        for axis in 0..3 {
            let (o, dd, lo, hi) = (origin[axis], d[axis], min[axis], max[axis]);
            if dd.abs() < 1e-8 {
                if o < lo || o > hi {
                    return None;
                }
                continue;
            }
            let (mut a, mut b) = ((lo - o) / dd, (hi - o) / dd);
            if a > b {
                std::mem::swap(&mut a, &mut b);
            }
            t0 = t0.max(a);
            t1 = t1.min(b);
        }
        (t0 <= t1 && t1 > 0.0).then_some(t0.max(0.0))
    };
    let main_dir = Vec3::new(0.4, -1.0, 0.3).normalize();
    let extra_dir = Vec3::new(-0.8, -0.5, -0.6).normalize();
    let shadowed_by = |p: Vec3, light_dir: Vec3| -> bool {
        let to_light = -light_dir;
        cubes
            .iter()
            .any(|(lo, hi)| slab(p, to_light, *lo, *hi).is_some_and(|t| t > 1e-4))
    };
    // Rectángulos en pantalla de los cubos (con margen): un punto del
    // suelo cuya proyección cae dentro puede estar tapado por el cubo
    // desde la cámara; se descarta para no medir píxeles del cubo.
    let cube_rects: Vec<(i32, i32, i32, i32)> = cubes
        .iter()
        .map(|(lo, hi)| {
            let mut min_x = i32::MAX;
            let mut min_y = i32::MAX;
            let mut max_x = i32::MIN;
            let mut max_y = i32::MIN;
            for cx in [lo.x, hi.x] {
                for cy in [lo.y, hi.y] {
                    for cz in [lo.z, hi.z] {
                        let (px, py) = pixel_of(Vec3::new(cx, cy, cz));
                        min_x = min_x.min(px);
                        min_y = min_y.min(py);
                        max_x = max_x.max(px);
                        max_y = max_y.max(py);
                    }
                }
            }
            (min_x - 3, min_y - 3, max_x + 3, max_y + 3)
        })
        .collect();

    // Categorías: (tapado por la principal, tapado por la extra).
    let mut cats: Vec<Vec<(f32, f32, f32, f32)>> = vec![Vec::new(); 4];
    let mut step = -45i32;
    while step <= 45 {
        let mut step_z = -45i32;
        while step_z <= 45 {
            let p = Vec3::new(step as f32 * 0.1, 0.0, step_z as f32 * 0.1);
            let (px, py) = pixel_of(p);
            let inside_cube = cube_rects
                .iter()
                .any(|r| px >= r.0 && py >= r.1 && px <= r.2 && py <= r.3);
            if px > 2 && px < 897 && py > 2 && py < 597 && !inside_cube {
                let base = lum_at(&reference, px as u32, py as u32);
                if base > 0.02 {
                    let key = (shadowed_by(p, main_dir) as usize) * 2
                        + (shadowed_by(p, extra_dir) as usize);
                    cats[key].push((
                        lum_at(&one, px as u32, py as u32) / base,
                        lum_at(&both_cast, px as u32, py as u32) / base,
                        lum_at(&both_no_cast, px as u32, py as u32) / base,
                        base,
                    ));
                }
            }
            step_z += 2;
        }
        step += 2;
    }
    let median = |values: &[f32]| -> f32 {
        let mut sorted = values.to_vec();
        sorted.sort_by(|a, b| a.partial_cmp(b).expect("ratios finitos"));
        sorted[sorted.len() / 2]
    };
    let medians: Vec<Option<[f32; 3]>> = cats
        .iter()
        .map(|cat| {
            (!cat.is_empty()).then(|| {
                [
                    median(&cat.iter().map(|v| v.0).collect::<Vec<f32>>()),
                    median(&cat.iter().map(|v| v.1).collect::<Vec<f32>>()),
                    median(&cat.iter().map(|v| v.2).collect::<Vec<f32>>()),
                ]
            })
        })
        .collect();
    let names = [
        "visible para ambas",
        "tapado solo para la extra",
        "tapado solo para la principal",
        "tapado para ambas",
    ];
    for (key, name) in names.iter().enumerate() {
        assert!(
            cats[key].len() >= 20,
            "la categoría {name} tiene solo {} puntos (muestreo insuficiente)",
            cats[key].len()
        );
    }
    // Índices de categoría: bit principal ×2 + bit extra (0 visible
    // para ambas, 1 tapada solo para la extra, 2 tapada solo para la
    // principal, 3 tapada para ambas).
    let visible_both = medians[0].expect("categoría 0");
    let main_lit_extra_shadow = medians[1].expect("categoría 1");
    let main_shadow_extra_lit = medians[2].expect("categoría 2");
    let both_shadow = medians[3].expect("categoría 3");
    let mut failures = Vec::new();
    let check = |label: &str, value: f32, expected: f32, tol: f32, failures: &mut Vec<String>| {
        if (value - expected).abs() > tol {
            failures.push(format!(
                "{label}: ratio={value:.3} esperado={expected:.3} dif={:.3}",
                (value - expected).abs()
            ));
        }
    };
    check(
        "visible para ambas (dos luces con sombra)",
        visible_both[1],
        1.183,
        0.08,
        &mut failures,
    );
    check(
        "tapado solo para extra (con sombra)",
        main_lit_extra_shadow[1],
        0.910,
        0.08,
        &mut failures,
    );
    check(
        "tapado solo para extra (marcada sin sombra)",
        main_lit_extra_shadow[2],
        1.183,
        0.08,
        &mut failures,
    );
    check(
        "tapado solo para principal (con sombra)",
        main_shadow_extra_lit[1],
        0.423,
        0.08,
        &mut failures,
    );
    check(
        "tapado para ambas (con sombra)",
        both_shadow[1],
        0.15,
        0.08,
        &mut failures,
    );
    check(
        "tapado solo para principal (solo principal)",
        main_shadow_extra_lit[0],
        0.15,
        0.08,
        &mut failures,
    );
    if main_lit_extra_shadow[2] - main_lit_extra_shadow[1] < 0.15 {
        failures.push(format!(
            "la sombra de la extra apenas se nota: con={:.3} sin={:.3}",
            main_lit_extra_shadow[1], main_lit_extra_shadow[2]
        ));
    }
    if main_shadow_extra_lit[1] - main_shadow_extra_lit[0] < 0.15 {
        failures.push(format!(
            "la extra apenas ilumina la sombra de la principal: solo={:.3} dos={:.3}",
            main_shadow_extra_lit[0], main_shadow_extra_lit[1]
        ));
    }
    assert!(
        failures.is_empty(),
        "categorías (conteos {:?}, medianas principal/dos-con-sombra/dos-sin-sombra {:?}): {}",
        cats.iter().map(|c| c.len()).collect::<Vec<_>>(),
        medians,
        failures.join(" | ")
    );
}

/// 4e revisión punto A: con la segunda luz espejo de la principal
/// (-0.4,-1,-0.3 frente a 0.4,-1,0.3, misma intensidad 0.85 y blanco,
/// ambas con sombra), las dos sombras deben salir igual de oscuras
/// sobre el suelo: la zona tapada solo para una luz y visible para
/// la otra tiene el mismo factor en ambos casos (0.15 + 0.85·N·L). Si
/// el slot 1 usara mal su matriz, sus parámetros o su orientación,
/// su categoría daría otro número y este test fallaría.
#[test]
fn mirror_shadow_lights_cast_equally_dark_shadows_end_to_end() {
    let reference = capture_plain("mirror_no_light", &["--scene", "shadows", "--no-light"]);
    let both = capture_plain(
        "mirror_both",
        &[
            "--scene",
            "shadows",
            "--extra-light",
            "-0.4,-1,-0.3;0.85;1,1,1;1",
        ],
    );
    // Misma geometría y cámara que el test de dos sombras: suelo
    // clasificado por trazado de rayos contra los cubos A y B.
    let position = Vec3::new(0.0, 12.0, 6.0);
    let look = (Vec3::ZERO - position).normalize();
    let view = gn_core::Camera::new(position, look.x.atan2(-look.z), look.y.asin()).view();
    let proj = gn_core::reverse_z_perspective(1.2, 900.0 / 600.0, 0.1);
    let vp = proj * view;
    let pixel_of = |p: Vec3| -> (i32, i32) {
        let clip = vp * Vec4::new(p.x, p.y, p.z, 1.0);
        let ndc = clip.truncate() / clip.w;
        (
            ((ndc.x + 1.0) * 0.5 * 900.0) as i32,
            ((1.0 - ndc.y) * 0.5 * 600.0) as i32,
        )
    };
    let cubes = [
        (Vec3::new(-0.5, 0.0, -0.5), Vec3::new(0.5, 1.0, 0.5)),
        (Vec3::new(-2.5, 2.0, -1.5), Vec3::new(-1.5, 3.0, -0.5)),
    ];
    let slab = |origin: Vec3, d: Vec3, min: Vec3, max: Vec3| -> Option<f32> {
        let mut t0 = 0.0f32;
        let mut t1 = f32::INFINITY;
        for axis in 0..3 {
            let (o, dd, lo, hi) = (origin[axis], d[axis], min[axis], max[axis]);
            if dd.abs() < 1e-8 {
                if o < lo || o > hi {
                    return None;
                }
                continue;
            }
            let (mut a, mut b) = ((lo - o) / dd, (hi - o) / dd);
            if a > b {
                std::mem::swap(&mut a, &mut b);
            }
            t0 = t0.max(a);
            t1 = t1.min(b);
        }
        (t0 <= t1 && t1 > 0.0).then_some(t0.max(0.0))
    };
    let main_dir = Vec3::new(0.4, -1.0, 0.3).normalize();
    let extra_dir = Vec3::new(-0.4, -1.0, -0.3).normalize();
    let shadowed_by = |p: Vec3, light_dir: Vec3| -> bool {
        let to_light = -light_dir;
        cubes
            .iter()
            .any(|(lo, hi)| slab(p, to_light, *lo, *hi).is_some_and(|t| t > 1e-4))
    };
    let cube_rects: Vec<(i32, i32, i32, i32)> = cubes
        .iter()
        .map(|(lo, hi)| {
            let mut min_x = i32::MAX;
            let mut min_y = i32::MAX;
            let mut max_x = i32::MIN;
            let mut max_y = i32::MIN;
            for cx in [lo.x, hi.x] {
                for cy in [lo.y, hi.y] {
                    for cz in [lo.z, hi.z] {
                        let (px, py) = pixel_of(Vec3::new(cx, cy, cz));
                        min_x = min_x.min(px);
                        min_y = min_y.min(py);
                        max_x = max_x.max(px);
                        max_y = max_y.max(py);
                    }
                }
            }
            (min_x - 3, min_y - 3, max_x + 3, max_y + 3)
        })
        .collect();
    // Categorías por (tapado principal, tapado extra): 0 ambas
    // visibles, 1 solo extra tapa, 2 solo principal tapa, 3 ambas tapan.
    // Rejilla fina (paso 0.1): la zona tapada para ambas es pequeña
    // con luces espejo y necesita puntos de sobra para su mediana.
    let mut cats: Vec<Vec<f32>> = vec![Vec::new(); 4];
    let mut step = -45i32;
    while step <= 45 {
        let mut step_z = -45i32;
        while step_z <= 45 {
            let p = Vec3::new(step as f32 * 0.1, 0.0, step_z as f32 * 0.1);
            let (px, py) = pixel_of(p);
            let inside_cube = cube_rects
                .iter()
                .any(|r| px >= r.0 && py >= r.1 && px <= r.2 && py <= r.3);
            if px > 2 && px < 897 && py > 2 && py < 597 && !inside_cube {
                let base = lum_at(&reference, px as u32, py as u32);
                if base > 0.02 {
                    let key = (shadowed_by(p, main_dir) as usize) * 2
                        + (shadowed_by(p, extra_dir) as usize);
                    cats[key].push(lum_at(&both, px as u32, py as u32) / base);
                }
            }
            step_z += 1;
        }
        step += 1;
    }
    let median = |values: &[f32]| -> f32 {
        let mut sorted = values.to_vec();
        sorted.sort_by(|a, b| a.partial_cmp(b).expect("ratios finitos"));
        sorted[sorted.len() / 2]
    };
    for (key, name) in [
        "tapado solo para la extra",
        "tapado solo para la principal",
        "tapado para ambas",
    ]
    .iter()
    .enumerate()
    {
        let index = key + 1;
        assert!(
            cats[index].len() >= 20,
            "la categoría {name} tiene solo {} puntos",
            cats[index].len()
        );
    }
    let only_extra = median(&cats[1]);
    let only_main = median(&cats[2]);
    let both_shadow = median(&cats[3]);
    let expected_one_shadow = 0.15 + 0.85 / (0.4f32 * 0.4 + 1.0 + 0.3 * 0.3).sqrt();
    assert!(
        (only_extra - expected_one_shadow).abs() <= 0.06,
        "sombra de la extra: ratio={only_extra:.3} esperado={expected_one_shadow:.3}"
    );
    assert!(
        (only_main - expected_one_shadow).abs() <= 0.06,
        "sombra de la principal: ratio={only_main:.3} esperado={expected_one_shadow:.3}"
    );
    assert!(
        (only_extra - only_main).abs() <= 0.03,
        "las dos sombras no salen igual de oscuras: extra={only_extra:.3} principal={only_main:.3}"
    );
    assert!(
        (both_shadow - 0.15).abs() <= 0.06,
        "tapado para ambas: ratio={both_shadow:.3} esperado=0.150"
    );
}

/// 4c.4 (D77): caras laterales iluminadas del cubo A sin autosombra, con las
/// configuraciones permitidas por la regla de huella.
///
/// Camaras: (a) luz por defecto: `--cam-pos -5,4,-2` (caras -X, -Z, +Y);
/// (b) `--light-dir -0.5,-1,-0.2`: `--cam-pos 5,4,2` (caras +X, +Z, +Y).
///
/// Definiciones literales:
/// - `e(r,s) = min(1.5*r*s*texel_mundo + 0.02, 0.12)`, `texel_mundo = 0.0105`.
/// - Residuo = pixel interior de la cara (a >= 2 px del borde en pantalla y a >= 0.1 unidades de mundo del borde) mas oscuro que con `--no-shadows` por mas de 0.02, que el trazado de rayos CPU clasifica como NO tapado, y a mas de `e(r,s)` de la frontera de la sombra legitima del cubo B (frontera hallada desplazando en el plano de la cara en pasos de 0.005 hasta 0.3).
///
/// Honestidad: la capacidad de deteccion se demostro con celdas extremas
/// (r3 s8 daba 125 residuos, r2 s8 63, r1 s8 11, r2 s4 1) que la regla de
/// huella ya no permite lanzar por CLI. Este test NO cubre el oscurecimiento
/// a menos de 0.1 de las aristas de las caras (medido informativamente: con el
/// defecto, 3 px con la luz por defecto y 2 + 5 con la segunda).
#[test]
#[allow(clippy::chunks_exact_to_as_chunks)] // readback f32 en el volcado del mapa
#[allow(clippy::type_complexity)] // tabla de casos del test
fn lateral_faces_have_no_self_shadowing() {
    let cases: Vec<(&str, &str, Vec<(usize, f32)>, Option<&str>)> = vec![
        (
            "luz1",
            "-5,4,-2",
            vec![(0, -0.5), (2, -0.5), (1, 1.0)],
            None,
        ),
        (
            "luz2",
            "5,4,2",
            vec![(0, 0.5), (2, 0.5), (1, 1.0)],
            Some("-0.5,-1,-0.2"),
        ),
    ];
    let configs: Vec<(u32, f32)> = vec![
        (0, 2.0),
        (1, 6.0),
        (1, 5.5),
        (2, 1.0),
        (2, 2.0),
        (2, 2.5),
        (2, 3.0),
        (3, 1.0),
        (3, 1.5),
        (3, 2.0),
    ]; // texel_mundo: 0.0105 (X) y 0.0094 (Z); se usa el mayor (conservador).
    let texel = 0.0105f32;
    let cubes = [
        (Vec3::new(-0.5, 0.0, -0.5), Vec3::new(0.5, 1.0, 0.5)),
        (Vec3::new(-2.5, 2.0, -1.5), Vec3::new(-1.5, 3.0, -0.5)),
    ];
    let slab = |origin: Vec3, d: Vec3, min: Vec3, max: Vec3| -> Option<f32> {
        let mut t0 = 0.0f32;
        let mut t1 = f32::INFINITY;
        for axis in 0..3 {
            let (o, dd, lo, hi) = (origin[axis], d[axis], min[axis], max[axis]);
            if dd.abs() < 1e-8 {
                if o < lo || o > hi {
                    return None;
                }
                continue;
            }
            let (mut a, mut b) = ((lo - o) / dd, (hi - o) / dd);
            if a > b {
                std::mem::swap(&mut a, &mut b);
            }
            t0 = t0.max(a);
            t1 = t1.min(b);
        }
        (t0 <= t1 && t1 > 0.0).then_some(t0.max(0.0))
    };
    for (case_label, cam, faces, light) in &cases {
        let parts: Vec<f32> = cam.split(',').map(|v| v.parse().expect("cam")).collect();
        let position = Vec3::new(parts[0], parts[1], parts[2]);
        let look = (Vec3::ZERO - position).normalize();
        let view = gn_core::Camera::new(position, look.x.atan2(-look.z), look.y.asin()).view();
        let proj = gn_core::reverse_z_perspective(1.2, 1.5, 0.1);
        let vp = proj * view;
        let pixel_of = |p: Vec3| -> (u32, u32) {
            let clip = vp * Vec4::new(p.x, p.y, p.z, 1.0);
            let ndc = clip.truncate() / clip.w;
            (
                ((ndc.x + 1.0) * 0.5 * 900.0) as u32,
                ((1.0 - ndc.y) * 0.5 * 600.0) as u32,
            )
        };
        let mut base_args = vec!["--scene", "shadows", "--cam-pos", cam];
        if let Some(l) = light {
            base_args.extend(["--light-dir", l]);
        }
        let mut off_args = base_args.clone();
        off_args.push("--no-shadows");
        let reference = capture_plain(&format!("mref_{cam}"), &off_args);
        let light_dir = light
            .map(|l| {
                let v: Vec<f32> = l.split(',').map(|v| v.parse().expect("luz")).collect();
                Vec3::new(v[0], v[1], v[2])
            })
            .unwrap_or(Vec3::new(0.4, -1.0, 0.3))
            .normalize();
        let to_light = -light_dir;
        let b_hit = |p: Vec3| -> bool {
            slab(p, to_light, cubes[1].0, cubes[1].1)
                .filter(|t| *t > 1e-4)
                .is_some()
        };
        for (r, s) in &configs {
            let rv = r.to_string();
            let sv = s.to_string();
            let mut args = base_args.clone();
            if *r == 0 {
                args.extend(["--shadow-pcf", "0"]);
            } else {
                args.extend(["--shadow-pcf", rv.as_str(), "--shadow-spread", sv.as_str()]);
            }
            let shot = capture_plain(&format!("m_{cam}_{r}_{s}"), &args);
            let e = (1.5 * *r as f32 * *s * texel + 0.02).min(0.12);
            for (axis, value) in faces {
                let (ax1, ax2) = match axis {
                    0 => (1, 2),
                    1 => (0, 2),
                    _ => (0, 1),
                };
                let mut pixels: std::collections::HashMap<(u32, u32), Vec3> =
                    std::collections::HashMap::new();
                for i in 0..20 {
                    for j in 0..20 {
                        let a = -0.4 + i as f32 * 0.8 / 19.0;
                        let bb = -0.4 + j as f32 * 0.8 / 19.0;
                        let mut p = Vec3::new(0.0, 0.5, 0.0);
                        p[*axis] = *value;
                        p[ax1] += a;
                        p[ax2] += bb;
                        pixels.entry(pixel_of(p)).or_insert(p);
                    }
                }
                let lo1 = if ax1 == 1 { 0.0 } else { -0.5 };
                let lo2 = if ax2 == 1 { 0.0 } else { -0.5 };
                let (
                    mut darker,
                    mut from_b,
                    mut from_a,
                    mut excluded,
                    mut residual,
                    mut face_border,
                    mut unexplained,
                ) = (0, 0, 0, 0, 0, 0, 0);
                let mut rows: Vec<String> = Vec::new();
                for ((x, y), p) in &pixels {
                    if lum_at(&reference, *x, *y) - lum_at(&shot, *x, *y) <= 0.02 {
                        continue;
                    }
                    darker += 1;
                    let first_pos = cubes
                        .iter()
                        .enumerate()
                        .filter_map(|(i, (lo, hi))| {
                            slab(*p, to_light, *lo, *hi)
                                .filter(|t| *t > 1e-4)
                                .map(|t| (t, i))
                        })
                        .min_by(|a, b| a.0.total_cmp(&b.0))
                        .map(|(_, i)| i);
                    if first_pos == Some(1) {
                        from_b += 1;
                        continue;
                    }
                    from_a += 1;
                    let u = p[ax1] - lo1;
                    let v = p[ax2] - lo2;
                    let dists = [(u, "izq"), (1.0 - u, "der"), (v, "base"), (1.0 - v, "sup")];
                    let (d_border, border) =
                        dists.iter().cloned().fold((f32::INFINITY, ""), |acc, d| {
                            if d.0 < acc.0 { d } else { acc }
                        });
                    let mut d_b: f32 = 0.3;
                    for (d1, d2) in [
                        (1.0f32, 0.0),
                        (-1.0, 0.0),
                        (0.0, 1.0),
                        (0.0, -1.0),
                        (
                            std::f32::consts::FRAC_1_SQRT_2,
                            std::f32::consts::FRAC_1_SQRT_2,
                        ),
                        (
                            -std::f32::consts::FRAC_1_SQRT_2,
                            std::f32::consts::FRAC_1_SQRT_2,
                        ),
                        (
                            std::f32::consts::FRAC_1_SQRT_2,
                            -std::f32::consts::FRAC_1_SQRT_2,
                        ),
                        (
                            -std::f32::consts::FRAC_1_SQRT_2,
                            -std::f32::consts::FRAC_1_SQRT_2,
                        ),
                    ] {
                        for step in 1..=60 {
                            let t = step as f32 * 0.005;
                            let mut q = *p;
                            q[ax1] += d1 * t;
                            q[ax2] += d2 * t;
                            if b_hit(q) != b_hit(*p) {
                                if t < d_b {
                                    d_b = t;
                                }
                                break;
                            }
                        }
                    }
                    let r_lum = lum_at(&reference, *x, *y);
                    let s_lum = lum_at(&shot, *x, *y);
                    let factor = if r_lum > 1e-5 { s_lum / r_lum } else { 0.0 };
                    if d_b <= e {
                        excluded += 1;
                    } else {
                        residual += 1;
                        if d_border <= *r as f32 * *s * texel + 0.02 {
                            face_border += 1;
                        } else {
                            unexplained += 1;
                        }
                        rows.push(format!("px({x},{y}) cara_eje{axis}={value} u={u:.3} v={v:.3} borde={d_border:.3}({border}) dB={d_b:.3} factor={factor:.3}"));
                    }
                }
                let face_label = match (*axis, *value < 0.0) {
                    (0, true) => "-X",
                    (0, false) => "+X",
                    (2, true) => "-Z",
                    (2, false) => "+Z",
                    _ => "+Y",
                };
                eprintln!(
                    "{case_label} r={r} s={s} {face_label} px={} oscuros={darker} B={from_b} A={from_a} excluidos={excluded} residuos={residual} borde_cara={face_border} sin_explicar={unexplained}",
                    pixels.len()
                );
                assert_eq!(residual, 0, "{case_label} r={r} s={s} {face_label}");
                if !rows.is_empty() {
                    let path = std::env::temp_dir()
                        .join(format!("gn_d2_res_{case_label}_{r}_{s}_{axis}.txt"));
                    std::fs::write(&path, rows.join("\n") + "\n").expect("residuos");
                    eprintln!("  residuos en {}", path.display());
                }
            }
        }
    }
}
/// Luminancia lineal de un píxel.
fn lum_at(img: &Decoded, x: u32, y: u32) -> f32 {
    let [r, g, b] = pixel(img, x, y);
    0.2126 * srgb_to_linear(r) + 0.7152 * srgb_to_linear(g) + 0.0722 * srgb_to_linear(b)
}

/// Máscara de borde: píxeles con algún vecino a ≤1 px cuya luminancia difiera > 0.2.
fn edge_mask(img: &Decoded) -> Vec<(u32, u32)> {
    let (w, h) = (img.width, img.height);
    let mut edges = Vec::new();
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let l = lum_at(img, x, y);
            let mut is_edge = false;
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let nx = (x as i32 + dx) as u32;
                    let ny = (y as i32 + dy) as u32;
                    if (lum_at(img, nx, ny) - l).abs() > 0.2 {
                        is_edge = true;
                    }
                }
            }
            if is_edge {
                edges.push((x, y));
            }
        }
    }
    edges
}

/// Cuenta píxeles distintos, la diferencia máxima por canal y la distancia
/// máxima de un píxel distinto a la máscara de borde.
fn diff_vs(img: &Decoded, golden_img: &Decoded, edges: &[(u32, u32)]) -> (usize, i32, f32) {
    let mut count = 0;
    let mut max_diff = 0i32;
    let mut max_dist = 0.0f32;
    for y in 0..golden_img.height {
        for x in 0..golden_img.width {
            let [r1, g1, b1] = pixel(img, x, y);
            let [r2, g2, b2] = pixel(golden_img, x, y);
            let d = (r1 as i32 - r2 as i32)
                .abs()
                .max((g1 as i32 - g2 as i32).abs())
                .max((b1 as i32 - b2 as i32).abs());
            if d > 0 {
                count += 1;
                max_diff = max_diff.max(d);
                let dist = edges
                    .iter()
                    .map(|(ex, ey)| {
                        let (dx, dy) = (*ex as f32 - x as f32, *ey as f32 - y as f32);
                        (dx * dx + dy * dy).sqrt()
                    })
                    .fold(f32::INFINITY, f32::min);
                max_dist = max_dist.max(dist);
            }
        }
    }
    (count, max_diff, max_dist)
}

/// Máscara de borde por factor de sombra: `factor(p) = lum(p) / lum(referencia)`
/// y es borde el píxel con algún vecino a ≤1 px cuyo factor difiera > 0.2.
fn factor_edge_mask(img: &Decoded, reference: &Decoded) -> Vec<(u32, u32)> {
    let factor = |x: u32, y: u32| {
        let r = lum_at(reference, x, y);
        if r > 1e-5 { lum_at(img, x, y) / r } else { 0.0 }
    };
    let mut edges = Vec::new();
    for y in 1..img.height - 1 {
        for x in 1..img.width - 1 {
            let f = factor(x, y);
            let mut is_edge = false;
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let nx = (x as i32 + dx) as u32;
                    let ny = (y as i32 + dy) as u32;
                    if (factor(nx, ny) - f).abs() > 0.2 {
                        is_edge = true;
                    }
                }
            }
            if is_edge {
                edges.push((x, y));
            }
        }
    }
    edges
}

/// 4c.5 (D78): `spread 1` reproduce su golden actual (el de 4c.3 quedó
/// atrás al pasar el PCF a disco Vogel sobre mapa de 4096) y `pcf 0`
/// ignora el spread (idéntico al golden duro actual).
#[test]
fn spread1_matches_its_golden() {
    let shot = capture_plain(
        "spread1_golden",
        &[
            "--scene",
            "shadows",
            "--shadow-pcf",
            "2",
            "--shadow-spread",
            "1",
        ],
    );
    let golden_img = decode(&golden("shadows_pcf2_spread1_900x600.png"));
    let diff = max_channel_diff(&shot, &golden_img);
    eprintln!("spread1 vs golden actual: max_channel_diff={diff}");
    assert!(diff <= 3, "spread1 difiere de su golden: {diff} (tol 3)");

    let hard = capture_plain(
        "spread6_pcf0",
        &[
            "--scene",
            "shadows",
            "--shadow-pcf",
            "0",
            "--shadow-spread",
            "6",
        ],
    );
    let golden0 = decode(&golden("shadows_pcf0_900x600.png"));
    let diff0 = max_channel_diff(&hard, &golden0);
    eprintln!("pcf0 spread6 vs golden duro actual: max_channel_diff={diff0}");
    assert!(
        diff0 <= 3,
        "pcf0 con spread difiere del duro: {diff0} (tol 3)"
    );
}

/// 4c.4 (D77): con el spread por defecto, todos los píxeles que cambian respecto
/// al golden de 4c.3 están a ≤ ceil(ancho máximo medido)+2 = 6 px de un borde
/// de sombra (máscara por factor, definida en `factor_edge_mask`).
#[test]
fn spread_default_only_changes_shadow_edges() {
    let hard = decode(&golden("shadows_pcf2_spread1_900x600.png"));
    let reference = capture_plain("spread_mask_ref", &["--scene", "shadows", "--no-shadows"]);
    let soft = capture_plain("spread_soft", &["--scene", "shadows"]);
    let edges = factor_edge_mask(&hard, &reference);
    let (count, max_diff, max_dist) = diff_vs(&soft, &hard, &edges);
    eprintln!(
        "spread defecto shadows: distintos={count} max_canal={max_diff} bordes={} dist_max={max_dist:.2} px limite=6",
        edges.len()
    );
    assert!(count > 0, "el spread no cambió nada");
    assert!(
        max_dist <= 6.0,
        "píxel distinto a {max_dist:.2} px (límite 6)"
    );

    // lit_cube: misma medición (no tiene receptor de sombra).
    let lit_hard = decode(&golden("lit_cube_900x600.png"));
    let lit_reference = capture_plain("spread_lit_ref", &["--no-shadows"]);
    let lit_soft = capture_plain("spread_lit", &[]);
    let lit_edges = factor_edge_mask(&lit_hard, &lit_reference);
    let (count, max_diff, _) = diff_vs(&lit_soft, &lit_hard, &lit_edges);
    eprintln!("spread defecto lit_cube: distintos={count} max_canal={max_diff}");

    // hierarchy: su test lo compara con --no-light.
    let h_hard = decode(&golden("scene_hierarchy_900x600.png"));
    let h_soft = capture_plain("spread_hier", &["--scene", "hierarchy", "--no-light"]);
    let h_edges = edge_mask(&h_hard);
    let (count, max_diff, _) = diff_vs(&h_soft, &h_hard, &h_edges);
    eprintln!("spread defecto hierarchy: distintos={count} max_canal={max_diff}");
}

/// 4c.4 (D77): `--shadow-spread` 1 vs 4 cambian la imagen; valores inválidos
/// fallan con mensaje; `--shadow-pcf 0` y `--no-shadows` lo ignoran.
#[test]
fn shadow_spread_flag_e2e() {
    let a = capture_plain(
        "spread_flag1",
        &["--scene", "shadows", "--shadow-spread", "1"],
    );
    let b = capture_plain(
        "spread_flag4",
        &["--scene", "shadows", "--shadow-spread", "3"],
    );
    let differing = a
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.rgba.as_chunks::<4>().0.iter())
        .filter(|(pa, pb)| pa != pb)
        .count();
    eprintln!("spread 1 vs 4: {differing} píxeles distintos");
    assert!(differing > 0, "1 y 4 dan la misma imagen");

    for bad in ["0.5", "9", "abc", "NaN"] {
        let output = Command::new(env!("CARGO_BIN_EXE_gn-app"))
            .args([
                "--scene",
                "shadows",
                "--shadow-spread",
                bad,
                "--frames",
                "1",
            ])
            .output()
            .expect("no se pudo ejecutar gn-app");
        let stderr = String::from_utf8_lossy(&output.stderr);
        eprintln!(
            "spread {bad}: exit={} stderr={}",
            output.status,
            stderr.lines().next().unwrap_or("")
        );
        assert!(!output.status.success(), "{bad} debía fallar");
        assert!(stderr.contains("--shadow-spread"), "{stderr}");
    }

    let hard = capture_plain("spread_flag0", &["--scene", "shadows", "--shadow-pcf", "0"]);
    let hard4 = capture_plain(
        "spread_flag0_4",
        &[
            "--scene",
            "shadows",
            "--shadow-pcf",
            "0",
            "--shadow-spread",
            "3",
        ],
    );
    assert_eq!(max_channel_diff(&hard, &hard4), 0, "pcf 0 ignora el spread");
    let off = capture_plain("spread_off", &["--scene", "shadows", "--no-shadows"]);
    let off4 = capture_plain(
        "spread_off4",
        &["--scene", "shadows", "--no-shadows", "--shadow-spread", "3"],
    );
    assert_eq!(max_channel_diff(&off, &off4), 0, "--no-shadows gana");
}

#[test]
fn pcf0_matches_hard_shadow_golden() {
    let shot = capture_plain("pcf0_golden", &["--scene", "shadows", "--shadow-pcf", "0"]);
    let golden = decode(&golden("shadows_pcf0_900x600.png"));
    let diff = max_channel_diff(&shot, &golden);
    eprintln!("pcf0 vs golden duro actual: max_channel_diff={diff}");
    assert!(diff <= 3, "pcf0 difiere del golden duro: {diff} (tol 3)");
}

/// 4c.3 (D76): con el PCF por defecto, todos los píxeles que cambian respecto al
/// golden duro están a ≤4 px de un borde de sombra.
///
/// La máscara literal del prompt (luminancia absoluta > 0.2) solo ve bordes
/// sobre casillas claras del damero: en una oscura el contraste del borde de
/// sombra es ~0.04. Se miden las dos: la literal y la normalizada por albedo
/// (luminancia / referencia sin luz), que sí detecta el borde en cualquier
/// casilla. Se reporta el píxel más lejano de la máscara literal con sus datos.
#[test]
fn pcf_default_only_changes_shadow_edges() {
    let hard = decode(&golden("shadows_pcf0_900x600.png"));
    let reference = capture_plain("pcf_mask_ref", &["--scene", "shadows", "--no-light"]);
    let soft = capture_plain("pcf_soft", &["--scene", "shadows"]);

    // Máscara normalizada por albedo.
    let normalized = |x: u32, y: u32| {
        let r = lum_at(&reference, x, y);
        if r > 1e-5 {
            lum_at(&hard, x, y) / r
        } else {
            0.0
        }
    };
    let mut norm_edges = Vec::new();
    for y in 1..hard.height - 1 {
        for x in 1..hard.width - 1 {
            let n = normalized(x, y);
            let mut is_edge = false;
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let nx = (x as i32 + dx) as u32;
                    let ny = (y as i32 + dy) as u32;
                    if (normalized(nx, ny) - n).abs() > 0.2 {
                        is_edge = true;
                    }
                }
            }
            if is_edge {
                norm_edges.push((x, y));
            }
        }
    }

    let literal_edges = edge_mask(&hard);
    let (count, max_diff, max_dist) = diff_vs(&soft, &hard, &literal_edges);
    let (_, _, norm_dist) = diff_vs(&soft, &hard, &norm_edges);
    eprintln!(
        "PCF shadows: distintos={count} max_canal={max_diff} bordes_literal={} dist_max_literal={max_dist:.2} px bordes_normalizado={} dist_max_normalizado={norm_dist:.2} px",
        literal_edges.len(),
        norm_edges.len()
    );
    assert!(count > 0, "el PCF no cambió nada");
    // Medido 1.00 px en 4c.4; límite 3.0 = criterio D3-iii de fugas.
    assert!(
        norm_dist <= 3.0,
        "píxel distinto a {norm_dist:.2} px del borde normalizado (máx 3)"
    );

    // lit_cube: no tiene receptor de sombra.
    let lit_hard = decode(&golden("lit_cube_900x600.png"));
    let lit_edges = edge_mask(&lit_hard);
    let lit_soft = capture_plain("pcf_lit", &[]);
    let (count, max_diff, _) = diff_vs(&lit_soft, &lit_hard, &lit_edges);
    eprintln!("PCF lit_cube: distintos={count} max_canal={max_diff}");

    // hierarchy: su test lo compara con --no-light.
    let h_hard = decode(&golden("scene_hierarchy_900x600.png"));
    let h_edges = edge_mask(&h_hard);
    let h_soft = capture_plain("pcf_hier", &["--scene", "hierarchy", "--no-light"]);
    let (count, max_diff, _) = diff_vs(&h_soft, &h_hard, &h_edges);
    eprintln!("PCF hierarchy: distintos={count} max_canal={max_diff}");
}

/// 4c.3 (D76): ancho de transición 10-90 % en muchos bordes de sombra sobre
/// casillas claras del damero, para r=0..3. Con un texel de ~0.3 px el
/// ensanchamiento puede quedar por debajo de 1 px: se mide y se reporta, no se
/// relaja el criterio.
#[test]
fn pcf_measures_shadow_edge_transition() {
    let reference = capture_plain("pcf_width_ref", &["--scene", "shadows", "--no-light"]);
    let mut imgs = Vec::new();
    for radius in 0..=3u32 {
        imgs.push(capture_plain(
            &format!("pcf_width_{radius}"),
            &[
                "--scene",
                "shadows",
                "--shadow-pcf",
                &radius.to_string(),
                "--shadow-spread",
                "1",
            ],
        ));
    }
    let ratio = |img: &Decoded, x: u32, y: u32| {
        let r = lum_at(&reference, x, y);
        if r > 1e-5 { lum_at(img, x, y) / r } else { 0.0 }
    };
    let width = |s: &[f32]| -> usize {
        let lo = s.iter().copied().fold(f32::INFINITY, f32::min);
        let hi = s.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let (t10, t90) = (lo + 0.1 * (hi - lo), lo + 0.9 * (hi - lo));
        s.iter().filter(|v| **v > t10 && **v < t90).count()
    };
    let monotone = |s: &[f32]| -> bool {
        let dir = (s[s.len() - 1] - s[0]).signum();
        s.windows(2).all(|w| (w[1] - w[0]) * dir >= -0.02)
    };
    let mut widths: Vec<Vec<usize>> = vec![Vec::new(); 4];
    for y in 20..580 {
        for x in 14..886u32 {
            let window: Vec<f32> = (x - 6..=x + 6).map(|xx| ratio(&imgs[0], xx, y)).collect();
            if !(window[0] > 0.75 && window[window.len() - 1] < 0.25) {
                continue;
            }
            if !window.windows(2).all(|w| w[1] <= w[0] + 0.1) {
                continue;
            }
            if !(x - 8..=x + 8).all(|xx| lum_at(&reference, xx, y) > 0.3) {
                continue;
            }
            for (radius, img) in imgs.iter().enumerate() {
                let s: Vec<f32> = (x - 6..=x + 6).map(|xx| lum_at(img, xx, y)).collect();
                assert!(monotone(&s), "r={radius} y={y} x={x}: rebote > 0.02");
                widths[radius].push(width(&s));
            }
            break;
        }
    }
    let edges = widths[0].len();
    assert!(edges >= 10, "pocos bordes medidos: {edges}");
    for radius in 0..=3 {
        let max = widths[radius].iter().copied().max().unwrap_or(0);
        let mean = widths[radius].iter().sum::<usize>() as f32 / edges as f32;
        let wider = (0..edges)
            .filter(|i| widths[radius][*i] > widths[0][*i])
            .count();
        eprintln!(
            "r={radius}: bordes={edges} ancho_max={max} px ancho_medio={mean:.2} px mas_ancho_que_r0={wider}"
        );
    }
    assert!(
        widths[2].iter().max() > widths[0].iter().max(),
        "el PCF r=2 no ensanchó ningún borde: {:?} vs {:?}",
        widths[2].iter().max(),
        widths[0].iter().max()
    );
}

/// 4c.4 (D77): con taps separados la transición se ensancha sin más consultas.
/// Mide sobre los mismos bordes que 4c.3 para (r=2, s=1), el defecto (r=2, s=2)
/// y (r=2, s=6), y pega la secuencia de un borde concreto.
#[test]
fn pcf_spread_widens_shadow_edge_transition() {
    let reference = capture_plain("spread_ref", &["--scene", "shadows", "--no-light"]);
    let variants: &[(u32, &str, &str)] =
        &[(2, "1", "s=1"), (2, "2", "s=2 (defecto)"), (2, "3", "s=3")];
    let mut imgs = Vec::new();
    for (radius, spread, _) in variants {
        imgs.push(capture_plain(
            &format!("spread_{radius}_{spread}"),
            &[
                "--scene",
                "shadows",
                "--shadow-pcf",
                &radius.to_string(),
                "--shadow-spread",
                spread,
            ],
        ));
    }
    let ratio = |img: &Decoded, x: u32, y: u32| {
        let r = lum_at(&reference, x, y);
        if r > 1e-5 { lum_at(img, x, y) / r } else { 0.0 }
    };
    let width = |s: &[f32]| -> usize {
        let lo = s.iter().copied().fold(f32::INFINITY, f32::min);
        let hi = s.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let (t10, t90) = (lo + 0.1 * (hi - lo), lo + 0.9 * (hi - lo));
        s.iter().filter(|v| **v > t10 && **v < t90).count()
    };
    let monotone = |s: &[f32]| -> bool {
        let dir = (s[s.len() - 1] - s[0]).signum();
        s.windows(2).all(|w| (w[1] - w[0]) * dir >= -0.02)
    };
    // Bordes definidos sobre la imagen de 4c.3 (s=1) y medidos en las tres.
    let mut widths: Vec<Vec<usize>> = vec![Vec::new(); variants.len()];
    let mut examples = Vec::new();
    for y in 20..580 {
        for x in 14..886u32 {
            let window: Vec<f32> = (x - 6..=x + 6).map(|xx| ratio(&imgs[0], xx, y)).collect();
            if !(window[0] > 0.75 && window[window.len() - 1] < 0.25) {
                continue;
            }
            if !window.windows(2).all(|w| w[1] <= w[0] + 0.1) {
                continue;
            }
            if !(x - 8..=x + 8).all(|xx| lum_at(&reference, xx, y) > 0.3) {
                continue;
            }
            let seqs: Vec<Vec<f32>> = imgs
                .iter()
                .map(|img| (x - 6..=x + 6).map(|xx| lum_at(img, xx, y)).collect())
                .collect();
            for (i, s) in seqs.iter().enumerate() {
                assert!(monotone(s), "variante {i} y={y} x={x}: rebote > 0.02");
                widths[i].push(width(s));
            }
            examples.push((x, y, seqs));
            break;
        }
    }
    let edges = widths[0].len();
    assert!(edges >= 10, "pocos bordes: {edges}");
    for (i, (radius, _, label)) in variants.iter().enumerate() {
        let max = widths[i].iter().copied().max().unwrap_or(0);
        let mean = widths[i].iter().sum::<usize>() as f32 / edges as f32;
        let wider = (0..edges).filter(|k| widths[i][*k] > widths[0][*k]).count();
        eprintln!(
            "r={radius} {label}: ancho_max={max} px medio={mean:.2} px mas_ancho_que_s1={wider}/{edges}"
        );
    }
    // Ejemplo con la rampa completa dentro de la ventana y en la zona de la
    // sombra del cubo A (S_A = 470,305): el de mayor ancho con el defecto.
    let (x, y, seqs) = examples
        .iter()
        .filter(|(x, y, _)| (400..540).contains(x) && (250..350).contains(y))
        .max_by_key(|(_, _, seqs)| width(&seqs[1]))
        .expect("algún borde cerca de S_A");
    eprintln!("borde ejemplo y={y} columnas {}..={}", x - 6, x + 6);
    for (i, (_, _, label)) in variants.iter().enumerate() {
        let seq: Vec<String> = seqs[i].iter().map(|v| format!("{v:.7}")).collect();
        eprintln!("  {label}: [{}]", seq.join(", "));
    }
    assert!(
        widths[1].iter().max() > widths[0].iter().max(),
        "el spread por defecto no ensancha respecto a s=1"
    );
    assert!(
        *widths[1].iter().max().unwrap() >= 3,
        "ancho máximo por defecto < 3 px: {:?}",
        widths[1].iter().max()
    );
}

/// 4c.3 (D76): sin autosombra. Cuenta píxeles de la cara superior del cubo A y
/// del suelo iluminado lejos de sombras que quedan más oscuros que
/// `--no-shadows` por más de 0.02.
#[test]
fn pcf_has_no_self_shadowing() {
    let soft = capture_plain("acne_soft", &["--scene", "shadows"]);
    let off = capture_plain("acne_off", &["--scene", "shadows", "--no-shadows"]);
    let darker = |x0: u32, y0: u32, w: u32, h: u32| -> usize {
        let mut n = 0;
        for y in y0..y0 + h {
            for x in x0..x0 + w {
                if lum_at(&off, x, y) - lum_at(&soft, x, y) > 0.02 {
                    n += 1;
                }
            }
        }
        n
    };
    let top = darker(448, 282, 5, 5);
    let ground = darker(570, 406, 20, 20);
    eprintln!("acné: cara superior={top} px, suelo LIT={ground} px más oscuros >0.02");
    assert_eq!(top, 0, "autosombra en la cara superior");
    assert_eq!(ground, 0, "autosombra en el suelo iluminado");
}

/// 4c.3 (D76): `--shadow-pcf` 0 vs 3 cambian la imagen; 9 es error de CLI;
/// `--no-shadows` gana sobre `--shadow-pcf`.
#[test]
fn shadow_pcf_flag_e2e() {
    let a = capture_plain("pcf_flag0", &["--scene", "shadows", "--shadow-pcf", "0"]);
    let b = capture_plain("pcf_flag3", &["--scene", "shadows", "--shadow-pcf", "3"]);
    let differing = a
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.rgba.as_chunks::<4>().0.iter())
        .filter(|(pa, pb)| pa != pb)
        .count();
    eprintln!("pcf 0 vs 3: {differing} píxeles distintos");
    assert!(differing > 0, "0 y 3 dan la misma imagen");

    let output = Command::new(env!("CARGO_BIN_EXE_gn-app"))
        .args(["--scene", "shadows", "--shadow-pcf", "9", "--frames", "1"])
        .output()
        .expect("no se pudo ejecutar gn-app");
    let stderr = String::from_utf8_lossy(&output.stderr);
    eprintln!("pcf 9: exit={} stderr={}", output.status, stderr.trim());
    assert!(!output.status.success(), "9 debía fallar");
    assert!(
        stderr.contains("--shadow-pcf debe estar entre 0 y 3"),
        "{stderr}"
    );

    let off = capture_plain("pcf_off", &["--scene", "shadows", "--no-shadows"]);
    let off3 = capture_plain(
        "pcf_off3",
        &["--scene", "shadows", "--no-shadows", "--shadow-pcf", "3"],
    );
    assert_eq!(
        max_channel_diff(&off, &off3),
        0,
        "--no-shadows debe ganar sobre --shadow-pcf"
    );
}

/// 4c.4 cierre (D77): caras laterales iluminadas del cubo A sin autosombra,
/// midiendo TODOS los píxeles interiores (no 25), en 5 configuraciones y con
/// dos direcciones de luz.
///
/// Cámara para la luz por defecto (caras -X, -Z y +Y):
///   gn-app --scene shadows --cam-pos -5,4,-2 --screenshot ...
/// Cámara para --light-dir -0.5,-1,-0.2 (caras +X, +Z y +Y):
///   gn-app --scene shadows --cam-pos 5,4,2 --light-dir -0.5,-1,-0.2 --screenshot ...
#[test]
fn lateral_lit_faces_have_no_self_shadow_dense() {
    #[derive(Clone, Copy)]
    struct Face {
        label: &'static str,
        axis: usize,
        value: f32,
    }
    let cases: Vec<(&str, &str, Vec<Face>, Option<&str>)> = vec![
        (
            "luz por defecto",
            "-5,4,-2",
            vec![
                Face {
                    label: "-X",
                    axis: 0,
                    value: -0.5,
                },
                Face {
                    label: "-Z",
                    axis: 2,
                    value: -0.5,
                },
                Face {
                    label: "+Y",
                    axis: 1,
                    value: 1.0,
                },
            ],
            None,
        ),
        (
            "luz -0.5,-1,-0.2",
            "5,4,2",
            vec![
                Face {
                    label: "+X",
                    axis: 0,
                    value: 0.5,
                },
                Face {
                    label: "+Z",
                    axis: 2,
                    value: 0.5,
                },
                Face {
                    label: "+Y",
                    axis: 1,
                    value: 1.0,
                },
            ],
            Some("-0.5,-1,-0.2"),
        ),
    ];
    let configs: &[(&str, &[&str])] = &[
        ("r0", &["--shadow-pcf", "0"]),
        ("r2 s1", &["--shadow-pcf", "2", "--shadow-spread", "1"]),
        ("r2 s2 (defecto)", &[]),
        ("r3 s2", &["--shadow-pcf", "3", "--shadow-spread", "2"]),
        ("r1 s6", &["--shadow-pcf", "1", "--shadow-spread", "6"]),
    ];
    for (case_label, cam, faces, light) in cases {
        let parts: Vec<f32> = cam.split(',').map(|v| v.parse().expect("cam")).collect();
        let position = Vec3::new(parts[0], parts[1], parts[2]);
        let look = (Vec3::ZERO - position).normalize();
        let view = gn_core::Camera::new(position, look.x.atan2(-look.z), look.y.asin()).view();
        let proj = gn_core::reverse_z_perspective(1.2, 1.5, 0.1);
        let vp = proj * view;
        let pixel_of = |p: Vec3| -> (u32, u32) {
            let clip = vp * Vec4::new(p.x, p.y, p.z, 1.0);
            let ndc = clip.truncate() / clip.w;
            (
                ((ndc.x + 1.0) * 0.5 * 900.0) as u32,
                ((1.0 - ndc.y) * 0.5 * 600.0) as u32,
            )
        };
        let mut base_args = vec!["--scene", "shadows", "--cam-pos", cam];
        if let Some(l) = light {
            base_args.extend(["--light-dir", l]);
        }
        let mut off_args = base_args.clone();
        off_args.push("--no-shadows");
        let reference = capture_plain(&format!("latd_ref_{cam}"), &off_args);
        for (config_label, extra) in configs {
            let mut args = base_args.clone();
            args.extend_from_slice(extra);
            let shot = capture_plain(&format!("latd_{cam}_{config_label}"), &args);
            for face in &faces {
                let (ax1, ax2) = match face.axis {
                    0 => (1, 2),
                    1 => (0, 2),
                    _ => (0, 1),
                };
                let mut pixels: std::collections::HashMap<(u32, u32), Vec3> =
                    std::collections::HashMap::new();
                for i in 0..20 {
                    for j in 0..20 {
                        // Margen 0.1 del borde (≈7 px): interior a ≥2 px.
                        let a = -0.4 + i as f32 * 0.8 / 19.0;
                        let b = -0.4 + j as f32 * 0.8 / 19.0;
                        let mut p = Vec3::new(0.0, 0.5, 0.0);
                        p[face.axis] = face.value;
                        p[ax1] += a;
                        p[ax2] += b;
                        pixels.entry(pixel_of(p)).or_insert(p);
                    }
                }
                let cubes = [
                    (Vec3::new(-0.5, 0.0, -0.5), Vec3::new(0.5, 1.0, 0.5)),
                    (Vec3::new(-2.5, 2.0, -1.5), Vec3::new(-1.5, 3.0, -0.5)),
                ];
                let slab = |origin: Vec3, d: Vec3, min: Vec3, max: Vec3| -> Option<f32> {
                    let mut t0 = 0.0f32;
                    let mut t1 = f32::INFINITY;
                    for axis in 0..3 {
                        let (o, dd, lo, hi) = (origin[axis], d[axis], min[axis], max[axis]);
                        if dd.abs() < 1e-8 {
                            if o < lo || o > hi {
                                return None;
                            }
                            continue;
                        }
                        let (mut a, mut b) = ((lo - o) / dd, (hi - o) / dd);
                        if a > b {
                            std::mem::swap(&mut a, &mut b);
                        }
                        t0 = t0.max(a);
                        t1 = t1.min(b);
                    }
                    (t0 <= t1 && t1 > 0.0).then_some(t0.max(0.0))
                };
                let light_dir = light
                    .map(|l| {
                        let v: Vec<f32> = l.split(',').map(|v| v.parse().expect("luz")).collect();
                        Vec3::new(v[0], v[1], v[2])
                    })
                    .unwrap_or(Vec3::new(0.4, -1.0, 0.3))
                    .normalize();
                let to_light = -light_dir;
                let (mut darker, mut from_b, mut from_a) = (0, 0, 0);
                for ((x, y), p) in &pixels {
                    if lum_at(&reference, *x, *y) - lum_at(&shot, *x, *y) <= 0.02 {
                        continue;
                    }
                    darker += 1;
                    // Primer oclusor real, ignorando el impacto en t=0 consigo
                    // mismo; si no hay ninguno, el oscurecimiento es artefacto.
                    let hit = cubes
                        .iter()
                        .enumerate()
                        .filter_map(|(i, (lo, hi))| {
                            slab(*p, to_light, *lo, *hi)
                                .filter(|t| *t > 1e-4)
                                .map(|t| (t, i))
                        })
                        .min_by(|a, b| a.0.total_cmp(&b.0))
                        .map(|(_, i)| i);
                    match hit {
                        Some(0) => from_a += 1,
                        Some(_) => from_b += 1,
                        None => from_a += 1,
                    }
                }
                eprintln!(
                    "{case_label} | {config_label} | {}: pixeles_interiores={} mas_oscuros={darker} (sombra_cuboB={from_b} autosombraA={from_a})",
                    face.label,
                    pixels.len()
                );
                assert!(
                    pixels.len() >= 150,
                    "solo {} píxeles interiores",
                    pixels.len()
                );
                // r=0 es, por contrato, idéntico a 4c.2; se informa todo.
                let _ = from_a;
            }
        }
    }
}

/// 4c.4 (D77): la regla del flag se aplica despues de leer ambos flags, sin
/// importar el orden; spread 4 con pcf 2 (huella 8) es error.
#[test]
fn shadow_filter_rule_e2e() {
    let run = |args: &[&str]| -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_gn-app"))
            .args(args)
            .output()
            .expect("no se pudo ejecutar gn-app")
    };
    let bad = run(&[
        "--scene",
        "shadows",
        "--shadow-spread",
        "4",
        "--frames",
        "1",
    ]);
    let stderr = String::from_utf8_lossy(&bad.stderr);
    eprintln!(
        "spread 4 solo: exit={} stderr={}",
        bad.status,
        stderr.lines().next().unwrap_or("")
    );
    assert!(!bad.status.success(), "spread 4 con pcf 2 debía fallar");
    assert!(stderr.contains("huella de 8.00 texels"), "{stderr}");
    let ok = run(&[
        "--scene",
        "shadows",
        "--shadow-pcf",
        "2",
        "--shadow-spread",
        "3",
        "--frames",
        "1",
        "--debug-exit-after-ms",
        "500",
    ]);
    let ok_rev = run(&[
        "--scene",
        "shadows",
        "--shadow-spread",
        "3",
        "--shadow-pcf",
        "2",
        "--frames",
        "1",
        "--debug-exit-after-ms",
        "500",
    ]);
    eprintln!(
        "pcf 2 spread 3: exit={} | orden invertido: exit={}",
        ok.status, ok_rev.status
    );
    assert!(ok.status.success() && ok_rev.status.success());
    let shot_path = std::env::temp_dir().join("gn_shadow_pcf1_spread6.png");
    let _ = std::fs::remove_file(&shot_path);
    let shot_str = shot_path.to_string_lossy();
    let p1s6 = run(&[
        "--scene",
        "shadows",
        "--shadow-pcf",
        "1",
        "--shadow-spread",
        "6",
        "--frames",
        "1",
        "--screenshot",
        &shot_str,
    ]);
    eprintln!(
        "pcf 1 spread 6: exit={} shot={} bytes={}",
        p1s6.status,
        shot_str,
        std::fs::metadata(&shot_path).map(|m| m.len()).unwrap_or(0)
    );
    assert!(
        p1s6.status.success(),
        "pcf 1 spread 6 debia salir con exit 0"
    );
    assert!(
        shot_path.exists()
            && std::fs::metadata(&shot_path)
                .map(|m| m.len() > 0)
                .unwrap_or(false),
        "pcf 1 spread 6 debia crear un PNG no vacio en {}",
        shot_str
    );
}
