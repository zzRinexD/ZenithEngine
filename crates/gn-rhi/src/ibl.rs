//! Generación procedural del entorno IBL (fase 3a).
//!
//! Cielo equirectangular + irradiancia difusa + BRDF LUT split-sum real.
//! Se calcula en CPU una sola vez al crear el renderer; los datos son LDR
//! (RGBA8 UNORM) y suficientes para el split-sum inicial.

use std::f32::consts::{PI, TAU};

fn sky_color(dir: [f32; 3]) -> [f32; 3] {
    let y = dir[1].clamp(-1.0, 1.0);
    let horizon = [0.62, 0.74, 0.92];
    let zenith = [0.16, 0.36, 0.78];
    let ground = [0.14, 0.12, 0.10];
    if y >= 0.0 {
        let t = y.powf(0.55);
        [
            horizon[0] + (zenith[0] - horizon[0]) * t,
            horizon[1] + (zenith[1] - horizon[1]) * t,
            horizon[2] + (zenith[2] - horizon[2]) * t,
        ]
    } else {
        let t = (-y).powf(0.6);
        [
            horizon[0] + (ground[0] - horizon[0]) * t,
            horizon[1] + (ground[1] - horizon[1]) * t,
            horizon[2] + (ground[2] - horizon[2]) * t,
        ]
    }
}

fn dir_from_equirect(u: f32, v: f32) -> [f32; 3] {
    let phi = (u - 0.5) * TAU;
    let theta = v * PI;
    let sin_theta = theta.sin();
    [sin_theta * phi.cos(), theta.cos(), sin_theta * phi.sin()]
}

fn equirect_uv(dir: [f32; 3]) -> (f32, f32) {
    let u = dir[2].atan2(dir[0]) / TAU + 0.5;
    let v = dir[1].clamp(-1.0, 1.0).acos() / PI;
    (u, v)
}

fn pack_rgb(rgb: [f32; 3]) -> [u8; 4] {
    [
        (rgb[0].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
        (rgb[1].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
        (rgb[2].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
        255,
    ]
}

/// Cielo procedural equirectangular en RGBA8 UNORM (fila 0 = cénit).
pub fn sky_equirect(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        let v = (y as f32 + 0.5) / height as f32;
        for x in 0..width {
            let u = (x as f32 + 0.5) / width as f32;
            let dir = dir_from_equirect(u, v);
            out.extend_from_slice(&pack_rgb(sky_color(dir)));
        }
    }
    out
}

/// Construye una base tangente alrededor de `n` para muestrear el hemisferio.
fn tangent_basis(n: [f32; 3]) -> ([f32; 3], [f32; 3]) {
    let up = if n[1].abs() < 0.99 {
        [0.0, 1.0, 0.0]
    } else {
        [1.0, 0.0, 0.0]
    };
    let t = normalize(cross(up, n));
    let b = cross(n, t);
    (t, b)
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn normalize(v: [f32; 3]) -> [f32; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-6);
    [v[0] / len, v[1] / len, v[2] / len]
}

/// Irradiancia difusa equirectangular: integral del cielo sobre el hemisferio
/// de cada normal (muestreo determinista de 64 direcciones coseno-ponderadas).
pub fn irradiance_equirect(width: u32, height: u32) -> Vec<u8> {
    const SAMPLES: u32 = 64;
    let mut out = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        let v = (y as f32 + 0.5) / height as f32;
        for x in 0..width {
            let u = (x as f32 + 0.5) / width as f32;
            let n = dir_from_equirect(u, v);
            let (t, b) = tangent_basis(n);
            let mut sum = [0.0f32; 3];
            for i in 0..SAMPLES {
                // Secuencia de Hammersley en el disco/hemisferio coseno.
                let fi = i as f32 + 0.5;
                let r = (fi / SAMPLES as f32).sqrt();
                let phi = fi * 2.39996323;
                let local = [r * phi.cos(), r * phi.sin(), (1.0 - r * r).max(0.0).sqrt()];
                let dir = normalize([
                    t[0] * local[0] + b[0] * local[1] + n[0] * local[2],
                    t[1] * local[0] + b[1] * local[1] + n[1] * local[2],
                    t[2] * local[0] + b[2] * local[1] + n[2] * local[2],
                ]);
                let c = sky_color(dir);
                sum[0] += c[0];
                sum[1] += c[1];
                sum[2] += c[2];
            }
            let inv = 1.0 / SAMPLES as f32;
            out.extend_from_slice(&pack_rgb([sum[0] * inv, sum[1] * inv, sum[2] * inv]));
        }
    }
    out
}

fn radical_inverse(mut bits: u32) -> f32 {
    bits = (bits << 16) | (bits >> 16);
    bits = ((bits & 0x5555_5555) << 1) | ((bits & 0xAAAA_AAAA) >> 1);
    bits = ((bits & 0x3333_3333) << 2) | ((bits & 0xCCCC_CCCC) >> 2);
    bits = ((bits & 0x0F0F_0F0F) << 4) | ((bits & 0xF0F0_F0F0) >> 4);
    bits = ((bits & 0x00FF_00FF) << 8) | ((bits & 0xFF00_FF00) >> 8);
    bits as f32 * 2.3283064365386963e-10
}

/// BRDF LUT split-sum real (integración de la BRDF GGX con N=V).
pub fn brdf_lut(width: u32, height: u32) -> Vec<u8> {
    const SAMPLES: u32 = 64;
    let mut out = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        let roughness = (y as f32 + 0.5) / height as f32;
        for x in 0..width {
            let n_dot_v = ((x as f32 + 0.5) / width as f32).max(1e-4);
            let v = [(1.0 - n_dot_v * n_dot_v).max(0.0).sqrt(), 0.0, n_dot_v];
            let n = [0.0, 0.0, 1.0];
            let mut a = 0.0f32;
            let mut b = 0.0f32;
            for i in 0..SAMPLES {
                let xi0 = i as f32 / SAMPLES as f32;
                let xi1 = radical_inverse(i);
                let phi = TAU * xi0;
                let cos_theta = ((1.0 - xi1) / (1.0 + (roughness * roughness - 1.0) * xi1))
                    .max(0.0)
                    .sqrt();
                let sin_theta = (1.0 - cos_theta * cos_theta).max(0.0).sqrt();
                let h = [phi.cos() * sin_theta, phi.sin() * sin_theta, cos_theta];
                let v_dot_h = (v[0] * h[0] + v[1] * h[1] + v[2] * h[2]).max(0.0);
                let n_dot_h = (n[0] * h[0] + n[1] * h[1] + n[2] * h[2]).max(0.0);
                let n_dot_l = (2.0 * v_dot_h * n_dot_h - v[2]).max(0.0);
                if n_dot_l > 0.0 {
                    let k = roughness * roughness * 0.5;
                    let g1_v = n_dot_v / (n_dot_v * (1.0 - k) + k + 1e-5);
                    let g1_l = n_dot_l / (n_dot_l * (1.0 - k) + k + 1e-5);
                    let g_vis = (g1_v * g1_l * v_dot_h) / (n_dot_h * n_dot_v + 1e-5);
                    let fc = (1.0 - v_dot_h).powi(5);
                    a += (1.0 - fc) * g_vis;
                    b += fc * g_vis;
                }
            }
            let inv = 1.0 / SAMPLES as f32;
            out.extend_from_slice(&[
                ((a * inv).clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
                ((b * inv).clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
                0,
                255,
            ]);
        }
    }
    out
}

/// Utilidad: dirección normalizada desde uv equirectangular (para pruebas).
pub fn equirect_dir_for_test(u: f32, v: f32) -> [f32; 3] {
    let _ = equirect_uv;
    dir_from_equirect(u, v)
}
