// UI diegética 3D (D134): quads con SDF sobre planos XY/XZ/ZY del mundo,
// proyectados con view_proj. Reutiliza el atlas RGBA para glifos/imágenes.
// Set 0: atlas (imagen + sampler) + UBO con view_proj.

struct Uniforms {
    view_proj: mat4x4<f32>,
}

struct VertexInput {
    @location(0) position: vec3f,
    @location(1) uv: vec2f,
    @location(2) color: vec4f,
    @location(3) border_color: vec4f,
    @location(4) local: vec2f,
    @location(5) half_size: vec2f,
    @location(6) corner_radius: f32,
    @location(7) border_width: f32,
    @location(8) mode: f32,
}

struct VertexOutput {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
    @location(1) color: vec4f,
    @location(2) border_color: vec4f,
    @location(3) local: vec2f,
    @location(4) half_size: vec2f,
    @location(5) corner_radius: f32,
    @location(6) border_width: f32,
    @location(7) mode: f32,
}

@group(0) @binding(0) var atlas: texture_2d<f32>;
@group(0) @binding(1) var atlas_sampler: sampler;
@group(0) @binding(2) var<uniform> uniforms: Uniforms;

@vertex
fn vs_main(input: VertexInput) -> VertexOutput {
    var output: VertexOutput;
    output.position = uniforms.view_proj * vec4f(input.position, 1.0);
    output.uv = input.uv;
    output.color = input.color;
    output.border_color = input.border_color;
    output.local = input.local;
    output.half_size = input.half_size;
    output.corner_radius = input.corner_radius;
    output.border_width = input.border_width;
    output.mode = input.mode;
    return output;
}

fn rounded_box_sdf(p: vec2f, half: vec2f, radius: f32) -> f32 {
    let r = clamp(radius, 0.0, min(half.x, half.y));
    let q = abs(p) - half + vec2f(r, r);
    return length(max(q, vec2f(0.0, 0.0))) + min(max(q.x, q.y), 0.0) - r;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4f {
    let d = rounded_box_sdf(input.local, input.half_size, input.corner_radius);
    let aa = max(fwidth(d), 0.0001);
    let outer = 1.0 - smoothstep(-aa, aa, d);
    let border = clamp(input.border_width, 0.0, min(input.half_size.x, input.half_size.y));
    var color = input.color;
    if (border > 0.0) {
        let fill = 1.0 - smoothstep(-aa, aa, d + border);
        color = mix(input.border_color, input.color, fill);
    }
    color.a *= outer;
    if (input.mode > 0.5) {
        let tex = textureSample(atlas, atlas_sampler, input.uv);
        color = vec4f(color.rgb * tex.rgb, color.a * tex.a);
    }
    if (color.a < 0.01) {
        discard;
    }
    return color;
}
