//! Test end-to-end: captura real y verificación del píxel central.

use std::{fs::File, path::PathBuf, process::Command};

/// Misma conversión que el motor, calculada aquí de forma independiente.
fn linear_to_srgb_8bit(linear: f32) -> u8 {
    let linear = linear.clamp(0.0, 1.0);
    let srgb = if linear <= 0.0031308 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    };
    (srgb * 255.0 + 0.5).floor().clamp(0.0, 255.0) as u8
}

fn expected_clear_pixel() -> [u8; 3] {
    [
        linear_to_srgb_8bit(0.39),
        linear_to_srgb_8bit(0.58),
        linear_to_srgb_8bit(0.93),
    ]
}

fn temp_png(label: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("gn_capture_{label}_{}.png", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}

fn run_capture(path: &PathBuf, frames: u32, size: Option<(u32, u32)>) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_gn-app"));
    command
        .arg("--screenshot")
        .arg(path)
        .arg("--frames")
        .arg(frames.to_string());
    if let Some((width, height)) = size {
        command.arg("--size").arg(format!("{width}x{height}"));
    }
    let output = command.output().expect("no se pudo ejecutar gn-app");
    assert!(
        output.status.success(),
        "la captura falló (frames={frames}):\n{}",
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
    let file = std::io::BufReader::new(File::open(path).expect("no se pudo abrir el PNG"));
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

fn center(decoded: &Decoded) -> [u8; 3] {
    let index = ((decoded.height / 2 * decoded.width + decoded.width / 2) * 4) as usize;
    [
        decoded.rgba[index],
        decoded.rgba[index + 1],
        decoded.rgba[index + 2],
    ]
}

fn assert_near(actual: [u8; 3], expected: [u8; 3]) {
    for (actual, expected) in actual.iter().zip(expected.iter()) {
        assert!(
            actual.abs_diff(*expected) <= 2,
            "píxel {actual:?} fuera de tolerancia vs {expected:?}"
        );
    }
}

#[test]
fn capture_with_one_and_ten_frames_is_identical() {
    let expected = expected_clear_pixel();
    let first_path = temp_png("frames1");
    let tenth_path = temp_png("frames10");

    // Tamaño distinto del por defecto: valida el row pitch del readback.
    run_capture(&first_path, 1, Some((900, 600)));
    run_capture(&tenth_path, 10, Some((900, 600)));

    let first = decode(&first_path);
    let tenth = decode(&tenth_path);
    assert_eq!((first.width, first.height), (900, 600));
    assert_eq!((tenth.width, tenth.height), (900, 600));
    assert_eq!(
        first.rgba, tenth.rgba,
        "las capturas con 1 y 10 frames difieren"
    );
    assert_near(center(&first), expected);
    assert_near(center(&tenth), expected);
}

#[test]
fn capture_default_size_matches_computed_srgb() {
    let path = temp_png("default");
    run_capture(&path, 2, None);
    let decoded = decode(&path);
    assert_eq!((decoded.width, decoded.height), (1280, 720));
    assert_near(center(&decoded), expected_clear_pixel());
}
