//! Tests end-to-end del cubo (2b): regresión 2a, órbita, depth, culling y golden.
//!
//! Se ejecutan con `--test-threads=1` porque abren una ventana Vulkan real
//! (ver AGENTS.md).

use std::{fs::File, io::BufReader, path::PathBuf, process::Command};

/// Misma conversión lineal → sRGB que el motor, calculada de forma independiente.
fn linear_to_srgb_8bit(linear: f32) -> u8 {
    let linear = linear.clamp(0.0, 1.0);
    let srgb = if linear <= 0.0031308 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    };
    (srgb * 255.0 + 0.5).floor().clamp(0.0, 255.0) as u8
}

fn expected_background() -> [u8; 3] {
    [
        linear_to_srgb_8bit(0.39),
        linear_to_srgb_8bit(0.58),
        linear_to_srgb_8bit(0.93),
    ]
}

fn temp_png(label: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("gn_cube_{label}_{}.png", std::process::id()));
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
fn orbit_camera_keeps_cube_centered_with_new_face() {
    let path = temp_png("orbit");
    run_capture(&path, 1, Some((900, 600)), &[]);
    let decoded = decode(&path);
    let background = expected_background();
    let center = pixel(&decoded, decoded.width / 2, decoded.height / 2);
    let corner = pixel(&decoded, 2, 2);
    assert!(
        center
            .iter()
            .zip(background.iter())
            .any(|(a, b)| a.abs_diff(*b) > 2),
        "el centro {center:?} no difiere del fondo {background:?}"
    );
    assert_near(corner, background, 2, "esquina");

    let golden = decode(&golden("texture_900x600.png"));
    assert!(
        max_channel_diff(&decoded, &golden) <= 3,
        "diferencia vs golden de textura: {} (tol 3)",
        max_channel_diff(&decoded, &golden)
    );
}

#[test]
fn face_on_samples_f_and_checker() {
    // Cámara frontal: la cara +Z llena el centro. UV (0.25,0.25) cae en la "F";
    // un punto más a la derecha cae en el tablero.
    let path = temp_png("faceon");
    run_capture(&path, 1, Some((900, 600)), &["--face-on"]);
    let decoded = decode(&path);
    let f = pixel(&decoded, 370, 240);
    let checker = pixel(&decoded, 420, 280);
    assert_near(f, [220, 30, 30], 2, "píxel dentro de la F");
    assert_near(checker, [60, 60, 60], 2, "píxel de tablero fuera de la F");
    assert_ne!(f, checker);
}

#[test]
fn depth_is_order_independent() {
    let a = temp_png("two_a");
    let b = temp_png("two_b");
    run_capture(&a, 1, Some((900, 600)), &["--two-cubes"]);
    run_capture(&b, 1, Some((900, 600)), &["--two-cubes", "--reverse-order"]);
    let da = decode(&a);
    let db = decode(&b);
    assert_eq!(
        max_channel_diff(&da, &db),
        0,
        "el orden de dibujo cambió la imagen: el depth no funciona"
    );
}

#[test]
fn back_face_culling_is_active() {
    let normal = temp_png("cull_normal");
    let flipped = temp_png("cull_flip");
    run_capture(&normal, 1, Some((900, 600)), &[]);
    run_capture(&flipped, 1, Some((900, 600)), &["--flip-winding"]);
    let dn = decode(&normal);
    let df = decode(&flipped);
    assert!(
        max_channel_diff(&dn, &df) > 2,
        "culling inactivo: la imagen no cambió al invertir el winding"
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
