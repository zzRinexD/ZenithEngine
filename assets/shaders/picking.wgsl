// Pass de picking del editor (D84): cada ítem se dibuja con un color plano
// único (sin textura ni luz) en un destino UNORM; el píxel leído bajo el
// cursor codifica la entidad. Mismo UBO de cámara que el pase principal.

struct Camera {
    view: mat4x4f,
    proj: mat4x4f,
    view_proj: mat4x4f,
    camera_pos: vec4f,
}

@group(0) @binding(0) var<uniform> camera: Camera;

struct Push {
    model: mat4x4f,
    color: vec4f,
}

var<immediate> push: Push;

@vertex
fn vs_main(@location(0) position: vec3f) -> @builtin(position) vec4f {
    return camera.view_proj * (push.model * vec4f(position, 1.0));
}

@fragment
fn fs_main() -> @location(0) vec4f {
    return push.color;
}
