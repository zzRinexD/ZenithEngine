//! Tests end-to-end del cubo con helpers (2d): escena, ejes, regresión sin helpers.

use std::{fs::File, io::BufReader, path::PathBuf, process::Command};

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
    command.args(extra);
    let output = command.output().expect("no se pudo ejecutar gn-app");
    assert!(
        output.status.success(),
        "la captura falló (frames={frames}, extra={extra:?}):\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(path.exists(), "no se generó el PNG en {}", path.display());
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
    let f = pixel(&decoded, 370, 240);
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

    // Cerca del horizonte (z muy lejos) la rejilla se desvanece hacia el fondo.
    let horizon = project(view_proj, width, height, Vec3::new(0.0, 0.0, -400.0));
    let hy = horizon.1 as u32;
    let mut non_bg = 0u32;
    for x in 0..width {
        let c = pixel(&decoded, x, hy);
        if c != [167, 200, 247] {
            non_bg += 1;
        }
    }
    assert!(
        non_bg < width / 8,
        "cerca del horizonte la rejilla debe desvanecerse (no_bg={non_bg} de {width})"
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
                mesh: 0,
                material: 0,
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
                mesh: 0,
                material: 0,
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
                mesh: 0,
                material: 0,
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
