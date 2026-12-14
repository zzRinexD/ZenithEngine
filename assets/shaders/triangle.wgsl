// Cubo texturizado con Lambert de hasta 8 luces direccionales (4e,
// D105) + sombra de una sola de ellas (D75). Cámara, luces y sombras
// en UBO (set 0), material en set 1. UV origen arriba-izquierda
// (D37). El pase principal es reverse-Z; el mapa de sombras usa
// profundidad normal, son independientes.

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
    // ambient_intensity.y. En lights_color, w = intensidad.
    lights_dir: array<vec4f, 8>,
    lights_color: array<vec4f, 8>,
    // x=ambiente (una sola vez), y=número de luces, z=habilitada,
    // w=índice de la luz con sombra (-1 si ninguna).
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

    // 4e (D105): las luces se suman; el ambiente se suma una sola vez
    // (radiance arranca en él) y NO se sombrea. Con una sola luz la
    // aritmética es la misma de antes: ambient + color*intensidad*
    // NdotL*shadow, término a término.
    let enabled = camera.ambient_intensity.z;
    let light_count = i32(camera.ambient_intensity.y);
    let shadow_index = i32(camera.ambient_intensity.w);
    var radiance = vec3f(camera.ambient_intensity.x);
    for (var li = 0; li < light_count; li = li + 1) {
        let l = normalize(-camera.lights_dir[li].xyz);
        let ndotl = max(0.0, dot(n, l));

        // Sombra (D75/D76): solo la luz con sombra muestrea el mapa
        // (PCF promediando comparaciones vecinas); las demás van con
        // shadow = 1. Fuera del mapa o más allá del far: iluminado.
        var shadow = 1.0;
        if (li == shadow_index && camera.shadow_params.x > 0.5) {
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
                        shadow_map,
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
                                shadow_map,
                                shadow_sampler,
                                tap_uv,
                                z_ref,
                            );
                        } else {
                            sum = sum + 1.0;
                        }
                    }
                }
                shadow = sum / taps;
        }
        }
        radiance += camera.lights_color[li].rgb * camera.lights_color[li].w * ndotl * shadow;
    }

    let lit = base.rgb * radiance;
    let result = mix(base.rgb, lit, enabled);
    return vec4f(result, base.a);
}
