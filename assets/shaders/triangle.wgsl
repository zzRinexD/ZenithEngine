// Cubo texturizado con Lambert de hasta 8 luces (direccional, punto,
// foco y área; 4e, D105): cada luz marcada proyecta su propia sombra
// (D75, máx. 4). La rama PBR (Cook-Torrance GGX) usa ambiente
// hemisférico + especular aproximado (trasplante #1 de Prowl); los
// bindings del set 2 (IBL) se conservan para cuando existan datos reales.
// Cámara, luces y sombras en UBO (set 0), material en set 1. UV
// origen arriba-izquierda (D37). El pase principal es reverse-Z; los
// mapas de sombras usan profundidad normal, son independientes.
//
// ---------------------------------------------------------------------------
// Código derivado de Prowl Engine (MIT License)
//   https://github.com/ProwlEngine/Prowl
//
// MIT License
//
// Copyright (c) 2023 Michael Sakharov
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.
//
// Origen del trasplante #1 (ambiente PBR): Prowl.Runtime/Assets/Defaults/
// Lighting.glsl:710-719 (CalculateAmbient) y StandardSurface.glsl:115-133
// (ambiente difuso/especular aproximado).
// ---------------------------------------------------------------------------

struct VertexInput {
    @location(0) position: vec3f,
    @location(1) normal: vec3f,
    @location(2) uv: vec2f,
}

struct VertexOutput {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
    @location(1) normal: vec3f,
    @location(2) world_pos: vec3f,
}

struct Camera {
    view: mat4x4f,
    proj: mat4x4f,
    view_proj: mat4x4f,
    camera_pos: vec4f,
    // 4e: hasta 8 luces; solo valen las primeras
    // ambient_intensity.y. En lights_color, w = intensidad; en
    // lights_dir, w = slot de sombra de esa luz (-1 si no proyecta).
    lights_dir: array<vec4f, 8>,
    lights_color: array<vec4f, 8>,
    // Extensión para tipos de luz: posición (w = tipo: 0 direccional,
    // 1 punto, 2 foco, 3 área) y parámetros (rango, cosenos del cono,
    // lado del cuadrado del área).
    lights_pos: array<vec4f, 8>,
    lights_params: array<vec4f, 8>,
    // x=ambiente (una sola vez), y=número de luces, z=habilitada,
    // w=número de luces con sombra asignadas.
    ambient_intensity: vec4f,
    // Ambiente hemisférico (trasplante #1, de Prowl): colores lineales de
    // cielo y suelo. La fuerza sigue en ambient_intensity.x.
    // w reservado.
    ambient_sky: vec4f,
    ambient_ground: vec4f,
    // Una matriz de luz por slot de sombra (4e revisión).
    light_view_projs: array<mat4x4f, 4>,
    // Por slot: x=clip por mundo en ortográfica o -far/(far-near) en
    // perspectiva (0 = slot sin uso), y=bias base, z=bias de pendiente,
    // w=texel en mundo.
    shadow_params: array<vec4f, 4>,
    // x=radio PCF (0..3), y=1/2048 (texel en uv), z=texel en mundo, w=reservado.
    shadow_pcf: vec4f,
    // Exposición de la cámara (multiplicador lineal antes del tonemap).
    exposure: vec4f,
}

@group(0) @binding(0) var<uniform> camera: Camera;
// Un mapa por slot de sombra (4e revisión); los slots sin uso
// enlazan la imagen del slot 0 y nunca se muestrean.
@group(0) @binding(1) var shadow_map0: texture_depth_2d;
@group(0) @binding(2) var shadow_sampler: sampler_comparison;
@group(0) @binding(3) var shadow_map1: texture_depth_2d;
@group(0) @binding(4) var shadow_map2: texture_depth_2d;
@group(0) @binding(5) var shadow_map3: texture_depth_2d;
@group(1) @binding(0) var albedo_tex: texture_2d<f32>;
@group(1) @binding(1) var normal_tex: texture_2d<f32>;
@group(1) @binding(2) var mr_tex: texture_2d<f32>;
@group(1) @binding(3) var emissive_tex: texture_2d<f32>;
@group(1) @binding(4) var samp: sampler;
@group(1) @binding(5) var ao_tex: texture_2d<f32>;

struct MaterialUniform {
    base_color_factor: vec4f,
    metallic_factor: f32,
    roughness_factor: f32,
    normal_scale: f32,
    occlusion_strength: f32,
    // xyz = emissive factor (base factor * strength); w = pbr_enabled (no se lee).
    emissive_factor: vec4f,
    // xyz = specular factor (F0); w = 0 metallic/roughness, 1 spec/gloss.
    specular_factor: vec4f,
    glossiness_factor: f32,
}

@group(1) @binding(6) var<uniform> material_params: MaterialUniform;
@group(1) @binding(7) var specular_tex: texture_2d<f32>;
@group(2) @binding(0) var irradiance_tex: texture_2d<f32>;
@group(2) @binding(1) var prefiltered_tex: texture_2d<f32>;
@group(2) @binding(2) var brdf_lut_tex: texture_2d<f32>;
@group(2) @binding(3) var ibl_sampler: sampler;

// Ajuste global de iluminación, común a gn-editor, gn-runtime y gn-app:
// escala de la luz directa y exposición antes del tonemapper. El tono final
// lo fija Khronos PBR Neutral para no quemar brillos ni lavar colores.
// tonemap en pase de post (tonemap.wgsl); este shader devuelve lineal.

// Disco Vogel fijo de 32 taps para el PCF con radio >= 1 (4c.5): cada offset
// se multiplica por la huella r*spread en texels, sin rotación por píxel.
const PCF_DISK_OFFSETS: array<vec2f, 32> = array<vec2f, 32>(
    vec2f(0.125, 0), vec2f(-0.15964504509396382, 0.14624793871007635),
    vec2f(0.024436232931163232, -0.27843827057380949), vec2f(0.201222239267184, 0.26245877852398108),
    vec2f(-0.36926755699328573, -0.065318231392241868), vec2f(0.34980246597105319, -0.22251569562745496),
    vec2f(-0.11700207908168805, 0.43524190226879855), vec2f(-0.22313565385811115, -0.42963412338560025),
    vec2f(0.48411511514205563, 0.17679806359514877), vec2f(-0.50364110851444921, 0.20789572822532171),
    vec2f(0.2427882944138661, -0.51882448293773287), vec2f(0.17941437394044654, 0.57200129582332027),
    vec2f(-0.54075700609576871, -0.31337973827026655), vec2f(0.63436952341711517, -0.13946436017686456),
    vec2f(-0.38714584516883516, 0.55067512615743619), vec2f(-0.089439654863192275, -0.69019964368141551),
    vec2f(0.54907175712620149, 0.46275825819356864), vec2f(-0.7388784713095301, 0.030554944530989489),
    vec2f(0.53895512521225586, -0.53633233447876472), vec2f(-0.036058185930087083, 0.77979151523175172),
    vec2f(-0.51281753190773727, -0.61452679271782518), vec2f(0.81235959341422415, 0.10930183432987865),
    vec2f(-0.688310640507431, 0.47890861567135146), vec2f(0.18808605734703482, -0.83606138233484262),
    vec2f(0.43503326559463334, 0.75919105489071), vec2f(-0.85044841034248586, -0.271316238632963),
    vec2f(0.82610240112611344, -0.38168026259379711), vec2f(-0.35788820172139563, 0.85515556191176445),
    vec2f(-0.319407334284336, -0.88803375769470294), vec2f(0.8499086353959916, 0.44668815909907811),
    vec2f(-0.94403464623001787, 0.24884450308850481), vec2f(0.536595808250202, -0.83452977092990066),
);

struct Push {
    model: mat4x4f,
    color: vec4f,
    uv_transform: vec4f,
    uv_rotation: f32,
    pbr_enabled: u32,
    occlusion_strength: f32,
    alpha_mode: u32,
    alpha_cutoff: f32,
    metallic_factor: f32,
    roughness_factor: f32,
    normal_scale: f32,
}

var<immediate> push: Push;

@vertex
fn vs_main(input: VertexInput) -> VertexOutput {
    var output: VertexOutput;
    let world = push.model * vec4f(input.position, 1.0);
    output.position = camera.view_proj * world;
    output.world_pos = world.xyz;
    output.uv = input.uv;
    // Normal del mundo: inversa traspuesta del 3x3 del modelo (D59).
    let c0 = push.model[0].xyz;
    let c1 = push.model[1].xyz;
    let c2 = push.model[2].xyz;
    let cof = mat3x3f(cross(c1, c2), cross(c2, c0), cross(c0, c1));
    let det = dot(c0, cross(c1, c2));
    let nm = cof * (1.0 / det);
    output.normal = normalize(nm * input.normal);
    return output;
}

// Factor de sombra de UN mapa (D75-D78, igual para cada luz con
// sombra en 4e revisión): PCF promediando comparaciones vecinas
// sobre `map` con la matriz y los parámetros de su slot. Fuera del
// mapa, detrás del ojo (z < 0, p. ej. puntos con el ojo en la luz) o
// más allá del far: iluminado (1.0).
fn shadow_factor(
    map: texture_depth_2d,
    view_proj: mat4x4f,
    params: vec4f,
    world_pos: vec3f,
    n: vec3f,
    ndotl: f32,
) -> f32 {
    let light_clip = view_proj * vec4f(world_pos, 1.0);
    let light_ndc = light_clip.xyz / light_clip.w;
    // Misma convención de filas que el pase de sombras (viewport positivo,
    // verificado con el volcado de 4c.1): u = (x+1)/2, v = (1-y)/2.
    let uv = vec2f(light_ndc.x * 0.5 + 0.5, 0.5 - light_ndc.y * 0.5);
    if (light_ndc.z > 1.0 || light_ndc.z < 0.0 || !all(uv >= vec2f(0.0)) || !all(uv <= vec2f(1.0))) {
        return 1.0;
    }
    let tan_theta = min(
        sqrt(max(1.0 - ndotl * ndotl, 0.0)) / max(ndotl, 0.25),
        2.0,
    );
    // Bias constante + pendiente (total ≤ 0.05, D76/D77), en mundo.
    // En perspectiva (foco/área, params.x < 0) el bias se convierte a clip
    // con la derivada real de la profundidad a la distancia del receptor;
    // así no se anula la sombra del suelo por exceso de bias.
    let bias_world = min(params.y + params.z * tan_theta, 0.05);
    let persp = params.x < 0.0;
    var bias = bias_world * params.x;
    if (persp) {
        bias = bias_world * max(-params.x - light_ndc.z, 0.0) / max(light_clip.w, 1e-4);
    }

    // Sesgo de plano receptor (D77): gradiente de profundidad de clip
    // de luz por unidad de uv, a partir de la normal y de las filas de
    // la matriz. Solo es exacto en proyección ortográfica (afín); la
    // perspectiva ya tiene su bias dependiente de la distancia.
    var grad = vec2f(0.0);
    if (!persp) {
        let m = view_proj;
        let r0 = vec3f(m[0][0], m[1][0], m[2][0]);
        let r1 = vec3f(m[0][1], m[1][1], m[2][1]);
        let r2 = vec3f(m[0][2], m[1][2], m[2][2]);
        let dir_u = cross(r1, n);
        let dir_v = cross(r0, n);
        let den_u = dot(r0, dir_u);
        let den_v = dot(r1, dir_v);
        if (abs(den_u) > 1e-9) {
            grad.x = 2.0 * dot(r2, dir_u) / den_u;
        }
        if (abs(den_v) > 1e-9) {
            grad.y = -2.0 * dot(r2, dir_v) / den_v;
        }
        // Clamp de caras rasantes: equivale a tanθ ≤ 5.
        let max_grad = 5.0 * params.w * params.x / camera.shadow_pcf.y;
        grad = clamp(grad, vec2f(-max_grad), vec2f(max_grad));
    }

    let radius = i32(camera.shadow_pcf.x);
    var sum = 0.0;
    var taps = 0.0;
    if (radius == 0) {
        // Con radio 0 el tap se centra en su texel: con el sampler
        // lineal reproduce la sombra dura anterior.
        let texel_uv = camera.shadow_pcf.y;
        let sample_uv = clamp(
            (floor(uv / texel_uv) + 0.5) * texel_uv,
            vec2f(0.5 * texel_uv),
            vec2f(1.0 - 0.5 * texel_uv),
        );
        sum = textureSampleCompare(
            map,
            shadow_sampler,
            sample_uv,
            light_ndc.z - bias,
        );
        taps = 1.0;
    } else {
        // Disco Vogel dentro de la huella r*spread (D77): las
        // proyecciones de los 32 taps sobre la normal del borde
        // quedan a menos de un texel entre sí, sin mesetas. El
        // radio en texels se dobla para conservar en mundo la
        // anchura de penumbra que tenía con el mapa de 2048.
        let footprint_uv = camera.shadow_pcf.y * f32(radius)
            * camera.shadow_pcf.w * 2.0;
        for (var i = 0; i < 32; i = i + 1) {
            let off = PCF_DISK_OFFSETS[i] * footprint_uv;
            let tap_uv = uv + off;
            taps = taps + 1.0;
            if (all(tap_uv >= vec2f(0.0)) && all(tap_uv <= vec2f(1.0))) {
                let z_ref = light_ndc.z + dot(grad, off) - bias;
                sum = sum + textureSampleCompare(
                    map,
                    shadow_sampler,
                    tap_uv,
                    z_ref,
                );
            } else {
                sum = sum + 1.0;
            }
        }
    }
    return sum / taps;
}

fn d_ggx(ndoth: f32, roughness: f32) -> f32 {
    let a = clamp(roughness * roughness, 0.001, 1.0);
    let a2 = a * a;
    let denom = ndoth * ndoth * (a2 - 1.0) + 1.0;
    return a2 / (3.14159265 * denom * denom + 1e-7);
}

fn f_schlick(cos_theta: f32, f0: vec3f) -> vec3f {
    return f0 + (vec3f(1.0) - f0) * pow(1.0 - cos_theta, 5.0);
}

fn fresnel_schlick_roughness(cos_theta: f32, F0: vec3f, roughness: f32) -> vec3f {
    let f = clamp(1.0 - cos_theta, 0.0, 1.0);
    return F0 + (max(vec3f(1.0 - roughness), F0) - F0) * pow(f, 5.0);
}

// Prowl Lighting.glsl:710-719 — ambiente hemisférico en lineal.
fn equirect_uv(dir: vec3f) -> vec2f {
    let u = atan2(dir.z, dir.x) / 6.28318530718 + 0.5;
    let v = acos(clamp(dir.y, -1.0, 1.0)) / 3.14159265359;
    return vec2f(u, v);
}

fn ambient_hemisphere(n: vec3f, sky: vec3f, ground: vec3f) -> vec3f {
    let up_dot = dot(n, vec3f(0.0, 1.0, 0.0));
    return mix(ground, sky, up_dot * 0.5 + 0.5);
}

fn g_schlick_ggx(ndotv: f32, roughness: f32) -> f32 {
    let r = roughness + 1.0;
    let k = (r * r) / 8.0;
    return ndotv / (ndotv * (1.0 - k) + k + 1e-7);
}

fn g_smith(ndotl: f32, ndotv: f32, roughness: f32) -> f32 {
    return g_schlick_ggx(ndotl, roughness) * g_schlick_ggx(ndotv, roughness);
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4f {
    let angle = push.uv_rotation * 0.017453292519943295;
    let c = cos(angle);
    let s = sin(angle);
    var uv = input.uv - vec2f(0.5, 0.5);
    uv = mat2x2f(c, s, -s, c) * uv;
    uv = uv + vec2f(0.5, 0.5);
    let tiling = max(push.uv_transform.xy, vec2f(0.001, 0.001));
    uv = uv * tiling + push.uv_transform.zw;
    let base = textureSample(albedo_tex, samp, uv) * push.color;
    // MASK: descarta los texels por debajo del umbral antes de iluminar.
    if (push.alpha_mode == 1u && base.a < push.alpha_cutoff) {
        discard;
    }

    if (push.pbr_enabled == 0u) {
        let n = normalize(input.normal);
        let enabled = camera.ambient_intensity.z;
        let light_count = i32(camera.ambient_intensity.y);
        var radiance = vec3f(camera.ambient_intensity.x);
        for (var li = 0; li < light_count; li = li + 1) {
            let kind = i32(camera.lights_pos[li].w);
            let axis = normalize(camera.lights_dir[li].xyz);
            var l = -axis;
            var attenuation = 1.0;
            if (kind != 0) {
                var to_light = camera.lights_pos[li].xyz - input.world_pos;
                if (kind == 3) {
                    let area_axis = axis;
                    let up_ref = select(vec3f(0.0, 1.0, 0.0), vec3f(1.0, 0.0, 0.0), abs(area_axis.y) > 0.999);
                    let right = normalize(cross(up_ref, area_axis));
                    let up = cross(area_axis, right);
                    let half_size = max(camera.lights_params[li].w, 0.0) * 0.5;
                    let rel = input.world_pos - camera.lights_pos[li].xyz;
                    let closest = camera.lights_pos[li].xyz
                        + right * clamp(dot(rel, right), -half_size, half_size)
                        + up * clamp(dot(rel, up), -half_size, half_size);
                    to_light = closest - input.world_pos;
                }
                let dist = length(to_light);
                l = to_light / max(dist, 1e-4);
                let range = max(camera.lights_params[li].x, 1e-4);
                let ratio = clamp(dist / range, 0.0, 1.0);
                let window = 1.0 - ratio * ratio;
                attenuation = window * window / (dist * dist + 1e-4);
                if (kind == 2) {
                    let cos_angle = dot(-l, axis);
                    let inner = camera.lights_params[li].y;
                    let outer = camera.lights_params[li].z;
                    let t = clamp((cos_angle - outer) / max(inner - outer, 1e-4), 0.0, 1.0);
                    attenuation *= t * t * (3.0 - 2.0 * t);
                }
            }
            let ndotl = max(0.0, dot(n, l));
            var shadow = 1.0;
            let slot = i32(camera.lights_dir[li].w);
            if (slot >= 0 && ndotl > 0.0 && camera.shadow_params[slot].x != 0.0) {
                let params = camera.shadow_params[slot];
                let m = camera.light_view_projs[slot];
                if (slot == 0) { shadow = shadow_factor(shadow_map0, m, params, input.world_pos, n, ndotl); }
                else if (slot == 1) { shadow = shadow_factor(shadow_map1, m, params, input.world_pos, n, ndotl); }
                else if (slot == 2) { shadow = shadow_factor(shadow_map2, m, params, input.world_pos, n, ndotl); }
                else { shadow = shadow_factor(shadow_map3, m, params, input.world_pos, n, ndotl); }
            }
            radiance += camera.lights_color[li].rgb * camera.lights_color[li].w * ndotl * shadow * attenuation;
        }
        let lit = base.rgb * radiance;
        let result = mix(base.rgb, lit, enabled);
        return vec4f(result, base.a);
    }

    // PBR Cook-Torrance GGX.
    let albedo = base.rgb;
    let mr = textureSample(mr_tex, samp, uv);
    // Factores glTF: valor final = factor × canal (G rugosidad, B metálico).
    // Sin textura MR, el material PBR sube una MR blanca 1x1 y el factor manda
    // solo; el fallback dieléctrico [0,204,0,255] queda para materiales no glTF.
    // Modo spec/gloss (KHR_materials_pbrSpecularGlossiness): una textura
    // RGBA con el color especular en RGB y la glossiness en A (sRGB), F0 =
    // specular y rugosidad = 1 - glossiness. El mapa MR se ignora. En el
    // otro modo las texturas son blancas y no se usan.
    let spec_gloss = material_params.specular_factor.w > 0.5;
    let specular_sample = textureSample(specular_tex, samp, uv);
    let metallic = select(
        clamp(mr.b * push.metallic_factor, 0.0, 1.0),
        0.0,
        spec_gloss,
    );
    let gloss = clamp(material_params.glossiness_factor * specular_sample.a, 0.0, 1.0);
    let roughness = select(
        clamp(max(mr.g * push.roughness_factor, 0.04), 0.0, 1.0),
        clamp(1.0 - gloss, 0.04, 1.0),
        spec_gloss,
    );
    var n_sample = textureSample(normal_tex, samp, uv).rgb * 2.0 - 1.0;
    n_sample.x = n_sample.x * push.normal_scale;
    n_sample.y = n_sample.y * push.normal_scale;
    n_sample = normalize(n_sample);
    let N0 = normalize(input.normal);
    let dp1 = dpdx(input.world_pos);
    let dp2 = dpdy(input.world_pos);
    let duv1 = dpdx(uv);
    let duv2 = dpdy(uv);
    let det = duv1.x * duv2.y - duv1.y * duv2.x;
    var N: vec3f = N0;
    if (abs(det) >= 1e-8) {
        var T = dp1 * duv2.y - dp2 * duv1.y;
        // Gram-Schmidt: ortonormalizar T contra N0.
        T = T - N0 * dot(N0, T);
        let tlen = length(T);
        if (tlen > 1e-8 && !(T.x != T.x || T.y != T.y || T.z != T.z)) {
            T = T / tlen;
            let B = normalize(cross(N0, T));
            if (!(B.x != B.x || B.y != B.y || B.z != B.z) && length(B) > 1e-8) {
                let TBN = mat3x3f(T, B, N0);
                let n_tangent = TBN * n_sample;
                let nlen = length(n_tangent);
                if (nlen > 1e-8 && !(n_tangent.x != n_tangent.x || n_tangent.y != n_tangent.y || n_tangent.z != n_tangent.z)) {
                    N = n_tangent / nlen;
                }
            }
        }
    }
    let V = normalize(camera.camera_pos.xyz - input.world_pos);
    let light_count = i32(camera.ambient_intensity.y);
    let emissive = textureSample(emissive_tex, samp, uv).rgb
        * material_params.emissive_factor.rgb;
    let ao_sample = textureSample(ao_tex, samp, uv);
    let ao = mix(1.0, ao_sample.r, push.occlusion_strength);
    var Lo = vec3f(0.0);
    for (var li = 0; li < light_count; li = li + 1) {
        let kind = i32(camera.lights_pos[li].w);
        let axis = normalize(camera.lights_dir[li].xyz);
        var l = -axis;
        var attenuation = 1.0;
        if (kind != 0) {
            var to_light = camera.lights_pos[li].xyz - input.world_pos;
            if (kind == 3) {
                let area_axis = axis;
                let up_ref = select(vec3f(0.0, 1.0, 0.0), vec3f(1.0, 0.0, 0.0), abs(area_axis.y) > 0.999);
                let right = normalize(cross(up_ref, area_axis));
                let up = cross(area_axis, right);
                let half_size = max(camera.lights_params[li].w, 0.0) * 0.5;
                let rel = input.world_pos - camera.lights_pos[li].xyz;
                let closest = camera.lights_pos[li].xyz
                    + right * clamp(dot(rel, right), -half_size, half_size)
                    + up * clamp(dot(rel, up), -half_size, half_size);
                to_light = closest - input.world_pos;
            }
            let dist = length(to_light);
            l = to_light / max(dist, 1e-4);
            let range = max(camera.lights_params[li].x, 1e-4);
            let ratio = clamp(dist / range, 0.0, 1.0);
            let window = 1.0 - ratio * ratio;
            attenuation = window * window / (dist * dist + 1e-4);
            if (kind == 2) {
                let cos_angle = dot(-l, axis);
                let inner = camera.lights_params[li].y;
                let outer = camera.lights_params[li].z;
                let t = clamp((cos_angle - outer) / max(inner - outer, 1e-4), 0.0, 1.0);
                attenuation *= t * t * (3.0 - 2.0 * t);
            }
        }
        let ndotl = max(dot(N, l), 0.0);
        var shadow = 1.0;
        let slot = i32(camera.lights_dir[li].w);
        if (slot >= 0 && ndotl > 0.0 && camera.shadow_params[slot].x != 0.0) {
            let params = camera.shadow_params[slot];
            let m = camera.light_view_projs[slot];
            if (slot == 0) { shadow = shadow_factor(shadow_map0, m, params, input.world_pos, N, ndotl); }
            else if (slot == 1) { shadow = shadow_factor(shadow_map1, m, params, input.world_pos, N, ndotl); }
            else if (slot == 2) { shadow = shadow_factor(shadow_map2, m, params, input.world_pos, N, ndotl); }
            else { shadow = shadow_factor(shadow_map3, m, params, input.world_pos, N, ndotl); }
        }
        let H = normalize(V + l);
        let NdotH = max(dot(N, H), 0.0);
        let VdotH = max(dot(V, H), 0.0);
        let NdotV = max(dot(N, V), 0.0);
        let f0_roughness = mix(vec3f(0.04), albedo, metallic);
        let f0_spec_gloss = material_params.specular_factor.rgb * specular_sample.rgb;
        let F0 = select(f0_roughness, f0_spec_gloss, spec_gloss);
        let D = d_ggx(NdotH, roughness);
        let F = f_schlick(VdotH, F0);
        let G = g_smith(ndotl, NdotV, roughness);
        let spec = D * F * G / max(4.0 * ndotl * NdotV, 0.001);
        let ks = F;
        let kd = (vec3f(1.0) - ks) * (1.0 - metallic);
        let radiance_light = camera.lights_color[li].rgb * camera.lights_color[li].w * attenuation * shadow;
        Lo += (kd * albedo + spec) * radiance_light * ndotl;
    }
    // Ambiente (trasplante #1, de Prowl StandardSurface.glsl:115-133):
    // hemisférico según la normal + especular aproximado con Fresnel
    // dependiente de la rugosidad. Sustituye al IBL de marcador (cubemap
    // 1x1 + BRDF LUT falsa) hasta que existan irradiancia/prefiltrado reales.
    // IBL split-sum (fase 3): irradiancia difusa + prefiltrado por rugosidad
    // (mips del entorno) + BRDF LUT integrada. El ambiente escala todo el IBL.
    let ibl_strength = camera.ambient_intensity.x;
    let irradiance = textureSampleLevel(
        irradiance_tex,
        ibl_sampler,
        equirect_uv(N),
        0.0,
    ).rgb;
    let R = reflect(-V, N);
    let prefiltered = textureSampleLevel(
        prefiltered_tex,
        ibl_sampler,
        equirect_uv(R),
        roughness * 8.0,
    ).rgb;
    let NdotV_ibl = max(dot(N, V), 0.0);
    let brdf = textureSampleLevel(
        brdf_lut_tex,
        ibl_sampler,
        vec2f(NdotV_ibl, roughness),
        0.0,
    ).rg;
    let F0_ibl = mix(vec3f(0.04), albedo, metallic);
    let kS = F0_ibl * brdf.x + vec3f(brdf.y);
    let kD = (vec3f(1.0) - kS) * (1.0 - metallic);
    let diffuse_ibl = kD * albedo * irradiance * ao;
    let spec_occlusion = 1.0 - roughness * roughness;
    let specular_ibl = prefiltered * kS * mix(spec_occlusion, 1.0, 0.25) * ao;
    let color = Lo + (diffuse_ibl + specular_ibl) * ibl_strength + emissive;
    return vec4f(color, base.a);
}

// Tonemap se aplica en el pase de post (tonemap.wgsl).
