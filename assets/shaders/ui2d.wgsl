// UI 2D: quads con SDF de caja redondeada, borde y muestreo opcional del
// atlas RGBA (glifos e imágenes). Las posiciones llegan ya en NDC desde la
// CPU; el espacio local del quad es el que evalúa el SDF.

struct VertexInput {
    @location(0) position: vec2f,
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

@vertex
fn vs_main(input: VertexInput) -> VertexOutput {
    var output: VertexOutput;
    output.position = vec4f(input.position, 0.0, 1.0);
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

// Distancia con signo a una caja redondeada centrada en el origen.
fn rounded_box_sdf(p: vec2f, half: vec2f, radius: f32) -> f32 {
    let r = clamp(radius, 0.0, min(half.x, half.y));
    let q = abs(p) - half + vec2f(r, r);
    return length(max(q, vec2f(0.0, 0.0))) + min(max(q.x, q.y), 0.0) - r;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4f {
    let d = rounded_box_sdf(input.local, input.half_size, input.corner_radius);
    // Antialiasing de 1 píxel por derivada del SDF.
    let aa = max(fwidth(d), 0.0001);
    let outer = 1.0 - smoothstep(-aa, aa, d);
    let border = clamp(input.border_width, 0.0, min(input.half_size.x, input.half_size.y));
    // Sin borde no se mezcla border_color (evita oscurecer el antialiasing);
    // con borde, la banda exterior es border_color y el interior color.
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
    return color;
}
