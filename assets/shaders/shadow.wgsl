// Pase de profundidad desde la luz direccional (4c.1). Solo escribe depth:
// no hay attachment de color y todavía no se muestrea en el pase principal.

struct VertexInput {
    @location(0) position: vec3f,
}

struct Push {
    model: mat4x4f,
    light_view_proj: mat4x4f,
}

var<immediate> push: Push;

@vertex
fn vs_main(input: VertexInput) -> @builtin(position) vec4f {
    return push.light_view_proj * (push.model * vec4f(input.position, 1.0));
}

// build.rs compila las dos etapas para cada WGSL; esta no escribe color.
@fragment
fn fs_main() {
}
