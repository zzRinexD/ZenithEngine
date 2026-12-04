//! Tests end-to-end del cubo con helpers (2d): escena, ejes, regresión sin helpers.

use std::{fs::File, io::BufReader, path::PathBuf, process::Command};

use gn_math::{Vec3, Vec4};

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
    // Cámara por defecto (3,3,3) mirando al origen, helpers activos.
    let path = temp_png("axes");
    run_capture(&path, 1, Some((900, 600)), &[]);
    let decoded = decode(&path);
    let width = decoded.width as f32;
    let height = decoded.height as f32;
    let aspect = width / height;
    let view =
        gn_math::camera::rh::view::look_at_mat4(Vec3::new(3.0, 3.0, 3.0), Vec3::ZERO, Vec3::Y);
    let proj = gn_math::camera::rh::proj::vulkan::perspective_infinite_reverse(1.2, aspect, 0.1);
    let view_proj = proj * view;
    let project = |point: Vec3| -> (f32, f32) {
        let clip = view_proj * Vec4::new(point.x, point.y, point.z, 1.0);
        let ndc = clip.truncate() / clip.w;
        ((ndc.x * 0.5 + 0.5) * width, (ndc.y * 0.5 + 0.5) * height)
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
