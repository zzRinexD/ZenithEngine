// Pase de post (tonemap): fullscreen, lee la escena lineal HDR (RGBA16F) y
// aplica Khronos PBR Neutral con la exposición de la cámara. Escribe al
// destino sRGB actual.
//
// Khronos PBR Neutral (Khronos Group, © 2024 The Khronos Group Inc.,
// licencia Apache-2.0; https://github.com/KhronosGroup/ToneMapping):
// trasplante WGSL de PBR_Neutral/pbrNeutral.glsl. Comprime solo los máximos y
// preserva mejor el color y los tonos oscuros que ACES.

struct Push {
    exposure: f32,
    _pad0: f32,
    _pad1: f32,
    _pad2: f32,
}

var<immediate> push: Push;

@group(0) @binding(0) var scene_tex: texture_2d<f32>;
@group(0) @binding(1) var scene_samp: sampler;

struct VSOut {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VSOut {
    var corners = array<vec2f, 3>(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
    var out: VSOut;
    out.position = vec4f(corners[index], 0.0, 1.0);
    // uv en [0,1], origen arriba-izquierda.
    out.uv = corners[index] * 0.5 + vec2f(0.5, 0.5);
    out.uv.y = 1.0 - out.uv.y;
    return out;
}

fn khronos_pbr_neutral(color: vec3f) -> vec3f {
    const start_compression = 0.8 - 0.04;
    const desaturation = 0.15;

    var c = color;
    let x = min(c.r, min(c.g, c.b));
    let offset = select(0.04, x - 6.25 * x * x, x < 0.08);
    c = c - offset;

    let peak = max(c.r, max(c.g, c.b));
    if (peak < start_compression) {
        return c;
    }
    let d = 1.0 - start_compression;
    let new_peak = 1.0 - d * d / (peak + d - start_compression);
    c = c * (new_peak / peak);

    let g = 1.0 - 1.0 / (desaturation * (peak - new_peak) + 1.0);
    return mix(c, vec3f(new_peak), g);
}

@fragment
fn fs_main(input: VSOut) -> @location(0) vec4f {
    let color = textureSampleLevel(scene_tex, scene_samp, input.uv, 0.0).rgb;
    let toned = khronos_pbr_neutral(color * push.exposure);
    return vec4f(toned, 1.0);
}