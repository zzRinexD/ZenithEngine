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

    // Atmósfera de la paleta exacta: cenit #4E79AB, horizonte #9AA0A2 y
    // hemisferio inferior #848E91. La paleta se da en sRGB y el destino
    // es _SRGB, así que se convierte a lineal antes de escribir.
    let sky_zenith = srgb_hex(0x4E, 0x79, 0xAB);
    let horizon_color = srgb_hex(0x9A, 0xA0, 0xA2);
    let ground = srgb_hex(0x84, 0x8E, 0x91);
    // Gradiente atmosférico del cielo y transición estrecha en el
    // horizonte: una línea fina, no una banda ancha.
    let sky = mix(horizon_color, sky_zenith, smoothstep(0.0, 0.8, direction.y));
    let line = mix(horizon_color, sky, smoothstep(0.0, 0.06, direction.y));
    let horizon = smoothstep(-0.04, 0.04, direction.y);
    return vec4f(mix(ground, line, horizon), 1.0);
}

// sRGB (0..1) a lineal: el color visible pedido es el hex.
fn srgb_to_linear(color: vec3f) -> vec3f {
    let low = color / 12.92;
    let high = pow((color + vec3f(0.055)) / 1.055, vec3f(2.4));
    return select(low, high, color > vec3f(0.04045));
}

// Color de la paleta (componentes 0..255) a lineal.
fn srgb_hex(red: f32, green: f32, blue: f32) -> vec3f {
    return srgb_to_linear(vec3f(red, green, blue) / 255.0);
}
