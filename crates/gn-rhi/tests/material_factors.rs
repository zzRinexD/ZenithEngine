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
    mesh: gn_core::Handle<gn_rhi::Mesh>,
) -> CapturedImage {
    let camera = Camera::new(Vec3::new(0.0, 0.0, 3.0), 0.0, 0.0);
    let items = vec![DrawItem {
        mesh,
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
        )
        .expect("material PBR");
    render_image(material, &mut renderer, mesh)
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
    render_image(material, &mut renderer, mesh)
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
