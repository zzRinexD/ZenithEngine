// Cubo texturizado con Lambert + ambiente. Cámara/luz en UBO (set 0),
// material en set 1. UV origen arriba-izquierda (D37). Reverse-Z.

struct VertexInput {
    @location(0) position: vec3f,
    @location(1) normal: vec3f,
    @location(2) uv: vec2f,
}

struct VertexOutput {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
    @location(1) normal: vec3f,
}

struct Camera {
    view: mat4x4f,
    proj: mat4x4f,
    view_proj: mat4x4f,
    camera_pos: vec4f,
    light_dir: vec4f,
    light_color: vec4f,
    ambient_intensity: vec4f,
}

@group(0) @binding(0) var<uniform> camera: Camera;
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
    output.position = camera.view_proj * (push.model * vec4f(input.position, 1.0));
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
    let ambient = camera.ambient_intensity.x;
    let intensity = camera.ambient_intensity.y;
    let enabled = camera.ambient_intensity.z;
    let lit = base.rgb * (ambient + camera.light_color.rgb * intensity * ndotl);
    let result = mix(base.rgb, lit, enabled);
    return vec4f(result, base.a);
}