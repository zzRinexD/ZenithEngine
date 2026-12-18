// Fondo del mundo con degradado de horizonte real: gris por debajo
// (oscureciéndose con la profundidad) y azul de cielo arriba, con una
// transición suave en el horizonte. Triángulo a pantalla completa sin
// depth: se dibuja antes que la escena.

struct Camera {
    view: mat4x4f,
    proj: mat4x4f,
    view_proj: mat4x4f,
    camera_pos: vec4f,
}

@group(0) @binding(0) var<uniform> camera: Camera;

struct VSOut {
    @builtin(position) position: vec4f,
    @location(0) ndc: vec2f,
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VSOut {
    // Triángulo que cubre la pantalla: uv (0,0), (2,0) y (0,2).
    let uv = vec2f(f32((index << 1u) & 2u), f32(index & 2u));
    var out: VSOut;
    out.position = vec4f(uv * 2.0 - 1.0, 0.0, 1.0);
    out.ndc = uv * 2.0 - 1.0;
    return out;
}

@fragment
fn fs_main(input: VSOut) -> @location(0) vec4f {
    // Rayo del píxel sin invertir matrices: las filas de la vista son los
    // ejes del mundo en espacio de cámara (derecha, arriba, atrás) y las
    // diagonales de la proyección dan las escalas en NDC.
    let right = vec3f(camera.view[0][0], camera.view[1][0], camera.view[2][0]);
    let up = vec3f(camera.view[0][1], camera.view[1][1], camera.view[2][1]);
    let forward = -vec3f(camera.view[0][2], camera.view[1][2], camera.view[2][2]);
    let direction = normalize(
        forward
            + right * (input.ndc.x / camera.proj[0][0])
            + up * (input.ndc.y / camera.proj[1][1])
    );

    // Cielo arriba, suelo gris abajo. En el horizonte, una línea FINA que
    // pasa de blanco al azul del cielo (y el suelo se oscurece hacia abajo,
    // que da la sensación de profundidad).
    let sky = vec3f(0.39, 0.58, 0.93);
    let ground_near = vec3f(0.32);
    let ground_far = vec3f(0.12);
    let ground = mix(ground_near, ground_far, clamp(-direction.y, 0.0, 1.0));
    let line = mix(vec3f(1.0), sky, smoothstep(0.0, 0.10, direction.y));
    let horizon = smoothstep(-0.03, 0.03, direction.y);
    return vec4f(mix(ground, line, horizon), 1.0);
}
