// Cubo texturizado con Lambert + sombra dura de la luz direccional (D75).
// Cámara, luz y sombras en UBO (set 0), material en set 1. UV origen
// arriba-izquierda (D37). El pase principal es reverse-Z; el mapa de sombras
// usa profundidad normal, son independientes.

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
    light_dir: vec4f,
    light_color: vec4f,
    ambient_intensity: vec4f,
    light_view_proj: mat4x4f,
    // x=usar sombras (0/1), y=clip por mundo, z=bias base, w=bias de pendiente.
    shadow_params: vec4f,
    // x=radio PCF (0..3), y=1/2048 (texel en uv), z=texel en mundo, w=reservado.
    shadow_pcf: vec4f,
}

@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var shadow_map: texture_depth_2d;
@group(0) @binding(2) var shadow_sampler: sampler_comparison;
@group(1) @binding(0) var albedo: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

struct Push {
    model: mat4x4f,
    color: vec4f,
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

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4f {
    let base = textureSample(albedo, samp, input.uv) * push.color;
    let n = normalize(input.normal);
    let l = normalize(-camera.light_dir.xyz);
    let ndotl = max(0.0, dot(n, l));

    // Sombra (D75/D76): PCF promediando (2r+1)² comparaciones vecinas.
    // Fuera del mapa o más allá del far: iluminado.
    var shadow = 1.0;
    if (camera.shadow_params.x > 0.5) {
        let light_clip = camera.light_view_proj * vec4f(input.world_pos, 1.0);
        let light_ndc = light_clip.xyz / light_clip.w;
        // Misma convención de filas que el pase de sombras (viewport positivo,
        // verificado con el volcado de 4c.1): u = (x+1)/2, v = (1-y)/2.
        let uv = vec2f(light_ndc.x * 0.5 + 0.5, 0.5 - light_ndc.y * 0.5);
        if (light_ndc.z <= 1.0 && all(uv >= vec2f(0.0)) && all(uv <= vec2f(1.0))) {
            let tan_theta = min(
                sqrt(max(1.0 - ndotl * ndotl, 0.0)) / max(ndotl, 0.25),
                2.0,
            );
            // Bias constante + pendiente (total ≤ 0.05, D76/D77).
            let bias = min(
                camera.shadow_params.z + camera.shadow_params.w * tan_theta,
                0.05,
            ) * camera.shadow_params.y;

            // Sesgo de plano receptor (D77): gradiente de profundidad de clip
            // de luz por unidad de uv, a partir de la normal y de las filas de
            // la matriz. La proyección es ortográfica (afín), así que el
            // gradiente es constante sobre el plano del receptor.
            let m = camera.light_view_proj;
            let r0 = vec3f(m[0][0], m[1][0], m[2][0]);
            let r1 = vec3f(m[0][1], m[1][1], m[2][1]);
            let r2 = vec3f(m[0][2], m[1][2], m[2][2]);
            let dir_u = cross(r1, n);
            let dir_v = cross(r0, n);
            let den_u = dot(r0, dir_u);
            let den_v = dot(r1, dir_v);
            var grad = vec2f(0.0);
            if (abs(den_u) > 1e-9) {
                grad.x = 2.0 * dot(r2, dir_u) / den_u;
            }
            if (abs(den_v) > 1e-9) {
                grad.y = -2.0 * dot(r2, dir_v) / den_v;
            }
            // Clamp de caras rasantes: equivale a tanθ ≤ 5.
            let max_grad = 5.0 * camera.shadow_pcf.z * camera.shadow_params.y
                / camera.shadow_pcf.y;
            grad = clamp(grad, vec2f(-max_grad), vec2f(max_grad));

            let radius = i32(camera.shadow_pcf.x);
            let step_uv = camera.shadow_pcf.y * camera.shadow_pcf.w;
            var sum = 0.0;
            var taps = 0.0;
            for (var y = -radius; y <= radius; y = y + 1) {
                for (var x = -radius; x <= radius; x = x + 1) {
                    // Taps separados `spread` texels (D77); con spread 1 es la
                    // rejilla contigua de D76.
                    let off = vec2f(f32(x), f32(y)) * step_uv;
                    let tap_uv = uv + off;
                    taps = taps + 1.0;
                    if (all(tap_uv >= vec2f(0.0)) && all(tap_uv <= vec2f(1.0))) {
                        // Profundidad de referencia del plano receptor en el uv
                        // de ESTE tap.
                        let z_ref = light_ndc.z + dot(grad, off) - bias;
                        // Con radio 0 el tap se centra en su texel: con el
                        // sampler lineal reproduce la sombra dura anterior.
                        var sample_uv = tap_uv;
                        if (radius == 0) {
                            let texel_uv = camera.shadow_pcf.y;
                            sample_uv = clamp(
                                (floor(tap_uv / texel_uv) + 0.5) * texel_uv,
                                vec2f(0.5 * texel_uv),
                                vec2f(1.0 - 0.5 * texel_uv),
                            );
                        }
                        sum = sum + textureSampleCompare(
                            shadow_map,
                            shadow_sampler,
                            sample_uv,
                            z_ref,
                        );
                    } else {
                        // Fuera del mapa: iluminado (igual que en 4c.2).
                        sum = sum + 1.0;
                    }
                }
            }
            shadow = sum / taps;
        }
    }

    let ambient = camera.ambient_intensity.x;
    let intensity = camera.ambient_intensity.y;
    let enabled = camera.ambient_intensity.z;
    // El ambiente NO se sombrea.
    let lit = base.rgb * (ambient + camera.light_color.rgb * intensity * ndotl * shadow);
    let result = mix(base.rgb, lit, enabled);
    return vec4f(result, base.a);
}
