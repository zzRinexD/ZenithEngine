// Cubo de colores. Los colores de vértice se interpretan como lineales;
// el attachment es SRGB, así que Vulkan los codifica al escribir.
// Reverse-Z: depth clear 0.0 y compare GREATER.

struct VertexInput {
    @location(0) position: vec3f,
    @location(1) color: vec3f,
}

struct VertexOutput {
    @builtin(position) position: vec4f,
    @location(0) color: vec3f,
}

// Push constants (128 bytes): model_view + proj.
struct Push {
    model_view: mat4x4f,
    proj: mat4x4f,
}

var<immediate> push: Push;

@vertex
fn vs_main(input: VertexInput) -> VertexOutput {
    var output: VertexOutput;
    output.position = push.proj * (push.model_view * vec4f(input.position, 1.0));
    output.color = input.color;
    return output;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4f {
    return vec4f(input.color, 1.0);
}