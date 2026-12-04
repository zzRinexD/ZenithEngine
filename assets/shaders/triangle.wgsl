// Cubo de colores con cámara en UBO (std140) y modelo en push constants.
// Reverse-Z: depth clear 0.0 y compare GREATER.

struct VertexInput {
    @location(0) position: vec3f,
    @location(1) color: vec3f,
}

struct VertexOutput {
    @builtin(position) position: vec4f,
    @location(0) color: vec3f,
}

// Camera UBO (std140): view, proj, view_proj, camera_pos.
struct Camera {
    view: mat4x4f,
    proj: mat4x4f,
    view_proj: mat4x4f,
    camera_pos: vec4f,
}

@group(0) @binding(0) var<uniform> camera: Camera;

// Model matrix por objeto (64 bytes).
struct Push {
    model: mat4x4f,
}

var<immediate> push: Push;

@vertex
fn vs_main(input: VertexInput) -> VertexOutput {
    var output: VertexOutput;
    output.position = camera.view_proj * (push.model * vec4f(input.position, 1.0));
    output.color = input.color;
    return output;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4f {
    return vec4f(input.color, 1.0);
}