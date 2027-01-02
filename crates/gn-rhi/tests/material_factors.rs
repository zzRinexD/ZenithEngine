//! Regresión de #8: los factores metálico y de rugosidad de glTF se aplican
//! al canal B (metálico) y G (rugosidad) de la textura MR, y también cuando no
//! hay textura MR (el factor solo, sin que el fallback dieléctrico lo anule).
use std::sync::Arc;

use gn_core::Camera;
use gn_math::{Mat4, Vec3};
use gn_rhi::{
    AlphaMode, CapturedImage, Context, DrawItem, LightData, LightKind, Renderer, TextureWrapMode,
};

fn quad(renderer: &mut Renderer) -> gn_core::Handle<gn_rhi::Mesh> {
    renderer
        .upload_mesh(
            &[
                [-1.0, -1.0, 0.0],
                [1.0, -1.0, 0.0],
                [1.0, 1.0, 0.0],
                [-1.0, 1.0, 0.0],
            ],
            &[[0.0, 0.0, 1.0]; 4],
            &[[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
            &[0, 1, 2, 0, 2, 3],
        )
        .expect("quad")
}

fn render_image(
    material: gn_rhi::MaterialHandle,
    renderer: &mut Renderer,
    mesh: &gn_core::Handle<gn_rhi::Mesh>,
) -> CapturedImage {
    let camera = Camera::new(Vec3::new(0.0, 0.0, 3.0), 0.0, 0.0);
    let items = vec![DrawItem {
        mesh: mesh.clone(),
        material,
        model: Mat4::IDENTITY,
    }];
    // Luz frontal para que el pico especular sea visible en el centro del quad.
    let dir = Vec3::new(0.0, 0.0, -1.0);
    let lights = [LightData {
        kind: LightKind::Directional,
        direction: dir.to_array(),
        color: [1.0, 1.0, 1.0],
        intensity: 0.8,
        casts_shadow: false,
        ..LightData::default()
    }];
    renderer.set_lights(&lights, 0.25);
    renderer
        .render_offscreen(64, 64, &camera, &items)
        .expect("render")
}

fn max_diff(a: &CapturedImage, b: &CapturedImage) -> u8 {
    let mut diff = 0u8;
    for (pa, pb) in a.rgba.chunks(4).zip(b.rgba.chunks(4)) {
        for channel in 0..3 {
            diff = diff.max(pa[channel].abs_diff(pb[channel]));
        }
    }
    diff
}

fn render_pbr(
    mr: Option<[u8; 4]>,
    metallic_factor: f32,
    roughness_factor: f32,
    color: [f32; 4],
) -> CapturedImage {
    let context = Arc::new(Context::new_headless().expect("contexto"));
    let mut renderer =
        Renderer::new_headless(context.clone(), 64, 64, false, true, true).expect("renderer");
    let mesh = quad(&mut renderer);
    let mr_arg = mr.as_ref().map(|p| (&p[..], 1u32, 1u32));
    let material = renderer
        .upload_material_pbr(
            color,
            None,
            None,
            mr_arg,
            None,
            None,
            1.0,
            metallic_factor,
            roughness_factor,
            TextureWrapMode::Repeat,
            [1.0, 1.0],
            [0.0, 0.0],
            0.0,
            AlphaMode::Opaque,
            0.5,
            1.0,
            false,
            [0.0, 0.0, 0.0],
            1.0,
            [0.04; 3],
            1.0,
            None,
            false,
        )
        .expect("material PBR");
    render_image(material, &mut renderer, &mesh)
}

fn render_simple(color: [f32; 4]) -> CapturedImage {
    let context = Arc::new(Context::new_headless().expect("contexto"));
    let mut renderer =
        Renderer::new_headless(context.clone(), 64, 64, false, true, true).expect("renderer");
    let mesh = quad(&mut renderer);
    let material = renderer
        .upload_material(
            color,
            None,
            TextureWrapMode::Repeat,
            [1.0, 1.0],
            [0.0, 0.0],
            0.0,
        )
        .expect("material simple");
    render_image(material, &mut renderer, &mesh)
}

const ORANGE_1x1: [u8; 4] = [255, 140, 20, 255];

fn orange_emissive() -> (&'static [u8], u32, u32) {
    (&ORANGE_1x1, 1, 1)
}

fn upload_pbr_emissive(
    renderer: &mut Renderer,
    color: [f32; 4],
    emissive: Option<(&'static [u8], u32, u32)>,
    emissive_factor: [f32; 3],
    emissive_strength: f32,
) -> gn_rhi::MaterialHandle {
    renderer
        .upload_material_pbr(
            color,
            None,
            None,
            None,
            emissive,
            None,
            1.0,
            0.0,
            1.0,
            TextureWrapMode::Repeat,
            [1.0, 1.0],
            [0.0, 0.0],
            0.0,
            AlphaMode::Opaque,
            0.5,
            1.0,
            false,
            emissive_factor,
            emissive_strength,
            [0.04; 3],
            1.0,
            None,
            false,
        )
        .expect("material PBR con emisivo")
}

fn render_emissive(
    color: [f32; 4],
    emissive: Option<(&'static [u8], u32, u32)>,
    emissive_factor: [f32; 3],
    emissive_strength: f32,
) -> CapturedImage {
    let context = Arc::new(Context::new_headless().expect("contexto"));
    let mut renderer =
        Renderer::new_headless(context.clone(), 64, 64, false, true, true).expect("renderer");
    let mesh = quad(&mut renderer);
    let material = upload_pbr_emissive(
        &mut renderer,
        color,
        emissive,
        emissive_factor,
        emissive_strength,
    );
    render_image(material, &mut renderer, &mesh)
}

#[test]
fn emissive_factor_and_strength_apply() {
    gn_log::init();
    gn_log::reset_validation_errors();
    let color = [0.2, 0.2, 0.2, 1.0];
    let base = render_emissive(color, None, [1.0, 1.0, 1.0], 1.0);
    let full = render_emissive(color, Some(orange_emissive()), [1.0, 1.0, 1.0], 1.0);
    let half = render_emissive(color, Some(orange_emissive()), [0.5, 0.5, 0.5], 1.0);
    let off = render_emissive(color, Some(orange_emissive()), [1.0, 1.0, 1.0], 0.0);

    assert!(
        max_diff(&base, &full) > 20,
        "el emisivo debe cambiar la imagen (diff={})",
        max_diff(&base, &full)
    );
    assert!(
        max_diff(&full, &half) > 5,
        "el factor de emisión debe escalar la contribución (diff={})",
        max_diff(&full, &half)
    );
    assert!(
        max_diff(&full, &off) > 20,
        "la intensidad de emisión a cero debe apagarla (diff={})",
        max_diff(&full, &off)
    );
    assert!(
        full.center[0] as i32 - full.center[2] as i32
            > base.center[0] as i32 - base.center[2] as i32 + 20,
        "el emisivo naranja debe aumentar R respecto a B: base={:?} full={:?}",
        base.center,
        full.center
    );
    gn_log::assert_clean("test emissive_factor_and_strength_apply");
}

#[test]
fn emissive_separates_material_cache_key() {
    gn_log::init();
    gn_log::reset_validation_errors();
    let context = Arc::new(Context::new_headless().expect("contexto"));
    let mut renderer =
        Renderer::new_headless(context.clone(), 64, 64, false, true, true).expect("renderer");
    let mesh = quad(&mut renderer);
    let color = [0.3, 0.3, 0.3, 1.0];
    let no_emissive = upload_pbr_emissive(&mut renderer, color, None, [1.0, 1.0, 1.0], 1.0);
    let with_emissive = upload_pbr_emissive(
        &mut renderer,
        color,
        Some(orange_emissive()),
        [1.0, 1.0, 1.0],
        1.0,
    );
    let img_no = render_image(no_emissive, &mut renderer, &mesh);
    let img_yes = render_image(with_emissive, &mut renderer, &mesh);
    assert!(
        max_diff(&img_no, &img_yes) > 20,
        "dos materiales con la misma albedo pero distinto emisivo no deben compartir caché (diff={})",
        max_diff(&img_no, &img_yes)
    );
    // Reutilizar las mismas entradas debe acertar la caché y dar la misma imagen.
    let with_emissive_again = upload_pbr_emissive(
        &mut renderer,
        color,
        Some(orange_emissive()),
        [1.0, 1.0, 1.0],
        1.0,
    );
    let no_emissive_again = upload_pbr_emissive(&mut renderer, color, None, [1.0, 1.0, 1.0], 1.0);
    assert_eq!(
        max_diff(
            &img_yes,
            &render_image(with_emissive_again, &mut renderer, &mesh)
        ),
        0,
        "el material con emisivo debe reutilizar su entrada de caché"
    );
    assert_eq!(
        max_diff(
            &img_no,
            &render_image(no_emissive_again, &mut renderer, &mesh)
        ),
        0,
        "el material sin emisivo debe reutilizar su entrada de caché"
    );
    gn_log::assert_clean("test emissive_separates_material_cache_key");
}

#[test]
fn gltf_metallic_and_roughness_factors_apply_with_and_without_mr_texture() {
    gn_log::init();
    gn_log::reset_validation_errors();
    let color = [0.8, 0.25, 0.1, 1.0];

    // Con textura MR: canal G=128 (rugosidad 0.5), B=128 (metálico 0.5).
    // El resultado es canal × factor.
    let mr = [0u8, 128, 128, 255];
    let with_mr_base = render_pbr(Some(mr), 1.0, 1.0, color);
    let with_mr_factored = render_pbr(Some(mr), 0.25, 2.0, color);
    let diff_mr = max_diff(&with_mr_base, &with_mr_factored);
    assert!(
        diff_mr > 5,
        "los factores deben cambiar la salida con textura MR (diff={diff_mr})"
    );

    // Sin textura MR: factor solo. Debe coincidir con una textura MR blanca
    // 1x1 (canal 1.0) y no con el fallback dieléctrico [0,204,0,255].
    let without_mr = render_pbr(None, 0.25, 0.5, color);
    let white_mr = render_pbr(Some([255, 255, 255, 255]), 0.25, 0.5, color);
    assert_eq!(
        max_diff(&without_mr, &white_mr),
        0,
        "sin textura MR el resultado debe ser factor × 1.0 (factor solo)"
    );

    // Y los factores deben cambiar la imagen de forma visible sin textura MR.
    let without_mr_base = render_pbr(None, 0.0, 1.0, color);
    let without_mr_metal = render_pbr(None, 1.0, 1.0, color);
    let diff_none = max_diff(&without_mr_base, &without_mr_metal);
    assert!(
        diff_none > 5,
        "el factor metálico debe verse sin textura MR (diff={diff_none})"
    );
    let without_mr_rough = render_pbr(None, 0.0, 0.2, color);
    let diff_rough = max_diff(&without_mr_base, &without_mr_rough);
    assert!(
        diff_rough > 5,
        "el factor de rugosidad debe verse sin textura MR (diff={diff_rough})"
    );

    // Material no glTF (primitiva): usa el fallback [0,204,0,255] y debe
    // conservarse idéntico a metálico 0 / rugosidad 0.8 sin textura MR.
    let simple = render_simple(color);
    let equivalent = render_pbr(None, 0.0, 0.8, color);
    assert_eq!(
        max_diff(&simple, &equivalent),
        0,
        "primitivas no glTF deben conservar el aspecto del fallback dieléctrico"
    );

    gn_log::assert_clean(
        "test gltf_metallic_and_roughness_factors_apply_with_and_without_mr_texture",
    );
}

const WHITE_1X1: [u8; 4] = [255, 255, 255, 255];
const HALF_1X1: [u8; 4] = [128, 128, 128, 255];

fn upload_pbr_spec_gloss(
    renderer: &mut Renderer,
    color: [f32; 4],
    specular_factor: [f32; 3],
    glossiness_factor: f32,
    specular_glossiness_texture: Option<(&[u8], u32, u32)>,
) -> gn_rhi::MaterialHandle {
    renderer
        .upload_material_pbr(
            color,
            None,
            None,
            None,
            None,
            None,
            1.0,
            0.0,
            1.0 - glossiness_factor,
            TextureWrapMode::Repeat,
            [1.0, 1.0],
            [0.0, 0.0],
            0.0,
            AlphaMode::Opaque,
            0.5,
            1.0,
            false,
            [0.0, 0.0, 0.0],
            1.0,
            specular_factor,
            glossiness_factor,
            specular_glossiness_texture,
            true,
        )
        .expect("material spec/gloss")
}

fn render_spec_gloss(
    color: [f32; 4],
    specular_factor: [f32; 3],
    glossiness_factor: f32,
) -> CapturedImage {
    let context = Arc::new(Context::new_headless().expect("contexto"));
    let mut renderer =
        Renderer::new_headless(context.clone(), 64, 64, false, true, true).expect("renderer");
    let mesh = quad(&mut renderer);
    let material = upload_pbr_spec_gloss(
        &mut renderer,
        color,
        specular_factor,
        glossiness_factor,
        None,
    );
    render_image(material, &mut renderer, &mesh)
}

#[test]
fn spec_gloss_f0_matches_dielectric_and_changes_reflection() {
    gn_log::init();
    gn_log::reset_validation_errors();
    let color = [0.5, 0.5, 0.5, 1.0];
    // F0 = 0.04 con glossiness 0.5 debe coincidir con metallic/roughness
    // dieléctrico metallic 0 / roughness 0.5: la conversión no degrada y la
    // física dieléctrica es la misma.
    let spec_dielectric = render_spec_gloss(color, [0.04; 3], 0.5);
    let mr_dielectric = render_pbr(None, 0.0, 0.5, color);
    assert_eq!(
        max_diff(&spec_dielectric, &mr_dielectric),
        0,
        "spec/gloss con F0 0.04 debe igualar al dieléctrico metallic/roughness"
    );

    // F0 1.0 cambia fuertemente el reflejo del mismo material.
    let spec_mirror = render_spec_gloss(color, [1.0; 3], 0.5);
    assert!(
        max_diff(&spec_dielectric, &spec_mirror) > 10,
        "F0 debe escalar el término especular (diff={})",
        max_diff(&spec_dielectric, &spec_mirror)
    );
    gn_log::assert_clean("test spec_gloss_f0_matches_dielectric_and_changes_reflection");
}

#[test]
fn spec_gloss_textures_separate_cache_key() {
    gn_log::init();
    gn_log::reset_validation_errors();
    let context = Arc::new(Context::new_headless().expect("contexto"));
    let mut renderer =
        Renderer::new_headless(context.clone(), 64, 64, false, true, true).expect("renderer");
    let mesh = quad(&mut renderer);
    let white = upload_pbr_spec_gloss(
        &mut renderer,
        [0.5, 0.5, 0.5, 1.0],
        [0.5; 3],
        1.0,
        Some((&WHITE_1X1, 1, 1)),
    );
    let half = upload_pbr_spec_gloss(
        &mut renderer,
        [0.5, 0.5, 0.5, 1.0],
        [0.5; 3],
        1.0,
        Some((&HALF_1X1, 1, 1)),
    );
    let img_white = render_image(white, &mut renderer, &mesh);
    let img_half = render_image(half, &mut renderer, &mesh);
    assert!(
        max_diff(&img_white, &img_half) > 5,
        "la textura de glossiness debe cambiar el material (diff={})",
        max_diff(&img_white, &img_half)
    );
    let white_again = upload_pbr_spec_gloss(
        &mut renderer,
        [0.5, 0.5, 0.5, 1.0],
        [0.5; 3],
        1.0,
        Some((&WHITE_1X1, 1, 1)),
    );
    assert_eq!(
        max_diff(&img_white, &render_image(white_again, &mut renderer, &mesh)),
        0,
        "misma entrada debe reutilizar la caché"
    );
    gn_log::assert_clean("test spec_gloss_textures_separate_cache_key");
}
