// Rejilla infinita (ilusión por desvanecimiento) en el plano Y=0.
// Quad centrado en la XZ de la cámara (snap a 10) y tamaño ±1000.

struct Camera {
    view: mat4x4f,
    proj: mat4x4f,
    view_proj: mat4x4f,
    camera_pos: vec4f,
}

@group(0) @binding(0) var<uniform> camera: Camera;

struct Push {
    model: mat4x4f,
}

var<immediate> push: Push;

struct VSOut {
    @builtin(position) position: vec4f,
    @location(0) world: vec3f,
}

@vertex
fn vs_main(@location(0) xz: vec2f) -> VSOut {
    var out: VSOut;
    let world = push.model * vec4f(xz.x, 0.0, xz.y, 1.0);
    out.world = world.xyz;
    out.position = camera.view_proj * world;
    return out;
}

fn line_mask(coord: f32, spacing: f32) -> f32 {
    let w = max(fwidth(coord), 1e-5);
    let d = abs(fract(coord / spacing - 0.5) - 0.5) * spacing;
    return 1.0 - smoothstep(0.0, w * 1.5, d);
}

@fragment
fn fs_main(input: VSOut) -> @location(0) vec4f {
    let minor = max(line_mask(input.world.x, 1.0), line_mask(input.world.z, 1.0));
    let major = max(line_mask(input.world.x, 10.0), line_mask(input.world.z, 10.0));
        let dist = distance(camera.camera_pos.xyz, input.world);
    let fade = 1.0 - smoothstep(80.0, 200.0, dist);

    var color = vec3f(0.35);
    var alpha = minor * 0.35 * fade;
    if (major > 0.0) {
        color = vec3f(0.7);
        alpha = major * 0.6 * fade;
    }
    // Eje X (z=0, línea a lo largo de X) en rojo; eje Z (x=0, línea a lo largo
    // de Z) en azul. Ancho CONSTANTE en píxeles (~1.5 px) vía fwidth, no en metros.
    let wx = max(fwidth(input.world.x), 1e-5);
    let wz = max(fwidth(input.world.z), 1e-5);
    if (abs(input.world.z) < wz * 1.5) {
        color = vec3f(1.0, 0.2, 0.2);
        alpha = 0.9 * fade;
    }
    if (abs(input.world.x) < wx * 1.5) {
        color = vec3f(0.2, 0.2, 1.0);
        alpha = 0.9 * fade;
    }
    return vec4f(color, alpha);
}