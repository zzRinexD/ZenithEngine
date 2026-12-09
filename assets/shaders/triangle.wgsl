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

    // Sombra dura (D75): profundidad del fragmento en el espacio de la luz
    // comparada con el mapa. Fuera del mapa o más allá del far: iluminado.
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
            let bias = (camera.shadow_params.z + camera.shadow_params.w * tan_theta)
                * camera.shadow_params.y;
            shadow = textureSampleCompare(
                shadow_map,
                shadow_sampler,
                uv,
                light_ndc.z - bias,
            );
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
