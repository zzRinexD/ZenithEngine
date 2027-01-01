//! Regresión de #6.1 y #6.2: la cadena Prowl calcula en lineal (albedo
//! decodificado a lineal) y el visor final codifica a sRGB (Tonemapper.shader:
//! 303 en Prowl; en Zenith lo hace el objetivo _SRGB al escribir). La rama
//! Prowl devuelve el lineal recortado `clamp(color)` y el hardware aplica una
//! sola codificación sRGB. Pre-decodificar la salida (#5e17474) anulaba esa
//! codificación y dejaba la imagen casi negra.
use std::sync::Arc;

use gn_core::Camera;
use gn_math::{Mat4, Vec3};
use gn_rhi::{AlphaMode, Context, DrawItem, LightData, LightKind, Renderer, TextureWrapMode};

fn lcg(state: &mut u32) -> u32 {
    *state = state.wrapping_mul(1664525).wrapping_add(1013904223);
    *state
}

fn noise(state: &mut u32) -> f32 {
    ((lcg(state) >> 24) as f32) / 255.0
}

/// Codificación sRGB (IEC 61966-2-1) que aplica el objetivo _SRGB de Zenith al
/// escribir el lineal que devuelve la rama Prowl.
fn srgb_encode(c: f32) -> f32 {
    if c <= 0.0031308 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

fn pixel(rgba: &[u8], width: u32, x: u32, y: u32) -> [u8; 3] {
    let index = ((y * width + x) * 4) as usize;
    [rgba[index], rgba[index + 1], rgba[index + 2]]
}

fn near(actual: [u8; 3], expected: [u8; 3], tolerance: u8, label: &str) {
    for channel in 0..3 {
        assert!(
            actual[channel].abs_diff(expected[channel]) <= tolerance,
            "{label}: canal {channel} actual={actual:?} esperado={expected:?} (tolerancia {tolerance})"
        );
    }
}

fn quad(renderer: &mut Renderer) -> gn_core::Handle<gn_rhi::Mesh> {
    renderer
        .upload_mesh(
            &[
                [-1.5, -1.5, 0.0],
                [1.5, -1.5, 0.0],
                [1.5, 1.5, 0.0],
                [-1.5, 1.5, 0.0],
            ],
            &[[0.0, 0.0, 1.0]; 4],
            &[[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
            &[0, 1, 2, 0, 2, 3],
        )
        .expect("quad")
}

fn make_renderer(width: u32, height: u32) -> (Arc<Context>, Renderer) {
    let context = Arc::new(Context::new_headless().expect("contexto sin superficie"));
    let renderer = Renderer::new_headless(context.clone(), width, height, false, true, true)
        .expect("renderer sin swapchain");
    (context, renderer)
}

/// La rama Prowl devuelve el lineal recortado y el objetivo _SRGB de Zenith lo
/// codifica una sola vez: el byte esperado es `round(255 * E(emisivo))`.
/// Antes de #6.1 se codificaba dos veces (bytes 168-222 para 32-128) y tras
/// #5e17474 se pre-decodificaba (byte 64 para 64), dejando la imagen casi negra.
#[test]
fn prowl_output_encoding_has_single_srgb_encode() {
    gn_log::init();
    gn_log::reset_validation_errors();
    let width = 64;
    let height = 64;
    let (_context, mut renderer) = make_renderer(width, height);
    let quad = quad(&mut renderer);
    let camera = Camera::new(Vec3::new(0.0, 0.0, 2.5), 0.0, 0.0);
    renderer.set_lighting_profile(1);
    renderer.set_lights(&[], 0.0);
    renderer.set_exposure(1.0);

    for value in [0u8, 32, 64, 128, 192, 255] {
        let texel = [value, value, value, 255];
        let emissive: Vec<u8> = texel.repeat(4);
        let material = renderer
            .upload_material_pbr(
                [1.0, 1.0, 1.0, 1.0],
                None,
                None,
                None,
                Some((&emissive, 2, 2)),
                None,
                1.0,
                TextureWrapMode::Clamp,
                [1.0, 1.0],
                [0.0, 0.0],
                0.0,
                AlphaMode::Opaque,
                0.5,
            )
            .expect("material emisivo");
        let item = DrawItem {
            mesh: quad.clone(),
            material,
            model: Mat4::IDENTITY,
        };
        let image = renderer
            .render_offscreen(width, height, &camera, &[item])
            .expect("render Prowl");
        let center = pixel(&image.rgba, width, width / 2, height / 2);
        let expected = (srgb_encode(f32::from(value) / 255.0) * 255.0).round() as u8;
        near(
            center,
            [expected, expected, expected],
            2,
            &format!("emisivo {value} en el perfil Prowl"),
        );
    }
    gn_log::assert_clean("test prowl_output_encoding_has_single_srgb_encode");
}

/// Superficie texturizada con detalle (albedo, y con/sin normal y MR): la
/// rama Prowl devuelve el lineal recortado y el objetivo _SRGB lo codifica una
/// sola vez. Los valores esperados son `E(clamp(lineal))` de esta escena
/// determinista (los bytes lineales previos eran [99,179,115], etc.).
#[test]
fn prowl_textured_surface_with_optional_normal_and_mr() {
    gn_log::init();
    gn_log::reset_validation_errors();
    let width = 96;
    let height = 96;
    let tex_size = 64u32;
    let (_context, mut renderer) = make_renderer(width, height);
    let quad = quad(&mut renderer);

    let mut rng = 0x1234_5678u32;
    let mut albedo = Vec::with_capacity((tex_size * tex_size * 4) as usize);
    let mut normal = Vec::with_capacity((tex_size * tex_size * 4) as usize);
    let mut mr = Vec::with_capacity((tex_size * tex_size * 4) as usize);
    for y in 0..tex_size {
        for x in 0..tex_size {
            let n = noise(&mut rng);
            let n2 = noise(&mut rng);
            let rock = ((x / 8 + y / 8) % 5) == 0;
            let (r, g, b) = if rock {
                (110.0 + 80.0 * n, 110.0 + 80.0 * n2, 115.0 + 70.0 * n)
            } else {
                (45.0 + 70.0 * n, 110.0 + 110.0 * n2, 35.0 + 60.0 * n)
            };
            albedo.extend_from_slice(&[r as u8, g as u8, b as u8, 255]);
            let nx = (noise(&mut rng) - 0.5) * 1.6;
            let ny = (noise(&mut rng) - 0.5) * 1.6;
            let nz = 1.0f32;
            let len = (nx * nx + ny * ny + nz * nz).sqrt();
            let enc = |v: f32| ((v / len) * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0;
            normal.extend_from_slice(&[enc(nx) as u8, enc(ny) as u8, enc(nz) as u8, 255]);
            let rough = (20.0 + 235.0 * n) as u8;
            let metal = if rock { (n2 > 0.85) as u8 * 255 } else { 0 };
            mr.extend_from_slice(&[255, rough, metal, 255]);
        }
    }
    let camera = Camera::new(Vec3::new(0.0, 0.0, 3.0), 0.0, 0.0);
    let dir = Vec3::new(0.4, -0.8, -0.45).normalize();
    let lights = [LightData {
        kind: LightKind::Directional,
        direction: dir.to_array(),
        color: [1.0, 1.0, 1.0],
        intensity: 1.0,
        casts_shadow: false,
        ..LightData::default()
    }];
    renderer.set_lighting_profile(1);
    renderer.set_lights(&lights, 1.0);
    renderer.set_exposure(1.0);

    let cases: [(&str, Option<(&[u8], u32, u32)>, Option<(&[u8], u32, u32)>); 4] = [
        ("sin normal ni MR", None, None),
        ("con normal", Some((&normal, tex_size, tex_size)), None),
        ("con MR", None, Some((&mr, tex_size, tex_size))),
        (
            "con normal y MR",
            Some((&normal, tex_size, tex_size)),
            Some((&mr, tex_size, tex_size)),
        ),
    ];
    let expected: [[u8; 3]; 4] = [
        [167, 218, 179],
        [182, 236, 193],
        [155, 202, 168],
        [178, 227, 189],
    ];
    for (i, (label, normal_arg, mr_arg)) in cases.into_iter().enumerate() {
        let material = renderer
            .upload_material_pbr(
                [1.0, 1.0, 1.0, 1.0],
                Some((&albedo, tex_size, tex_size)),
                normal_arg,
                mr_arg,
                None,
                None,
                1.0,
                TextureWrapMode::Repeat,
                [2.0, 2.0],
                [0.0, 0.0],
                0.0,
                AlphaMode::Opaque,
                0.5,
            )
            .expect("material pbr");
        let item = DrawItem {
            mesh: quad.clone(),
            material,
            model: Mat4::IDENTITY,
        };
        let image = renderer
            .render_offscreen(width, height, &camera, &[item])
            .expect("render Prowl texturizado");
        let center = pixel(&image.rgba, width, width / 2, height / 2);
        near(center, expected[i], 3, label);
    }
    gn_log::assert_clean("test prowl_textured_surface_with_optional_normal_and_mr");
}
