// Rejilla infinita en el plano Y=-0.1 (0.1 por debajo del origen, para que
// los objetos apoyados en Y=0 no z-fighteen con sus líneas) por
// intersección rayo-plano en espacio de pantalla: un triángulo que cubre el
// viewport reconstruye el rayo de cada píxel con inv(view_proj) y lo corta
// con ese plano. No hay quad: la rejilla no tiene borde y llega hasta el
// horizonte. La profundidad del corte se escribe (frag_depth) para que la
// geometría opaca la siga tapando como antes.
// Multinivel (1, 10 y 100 unidades): cada nivel se dibuja nítido mientras su
// celda ocupa píxeles de sobra y, al dejar de resolverse, se sustituye por su
// TINTE MEDIO (el promedio de sus líneas) en vez de desaparecer: no hay saltos
// de tamaño ni aliasing. Coste acotado: el píxel se descarta si no aporta.

struct Camera {
    view: mat4x4f,
    proj: mat4x4f,
    view_proj: mat4x4f,
    camera_pos: vec4f,
}

@group(0) @binding(0) var<uniform> camera: Camera;

struct Push {
    inv_view_proj: mat4x4f,
}

var<immediate> push: Push;

// Altura del plano de la rejilla del mundo (0.1 por debajo del origen).
const GRID_Y: f32 = -0.1;

struct VSOut {
    @builtin(position) position: vec4f,
    @location(0) ndc: vec2f,
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VSOut {
    // Triángulo que cubre el viewport entero: (-1,-1), (3,-1), (-1,3).
    var corners = array<vec2f, 3>(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
    var out: VSOut;
    out.position = vec4f(corners[index], 0.0, 1.0);
    out.ndc = corners[index];
    return out;
}

fn line_mask(coord: f32, spacing: f32, w: f32) -> f32 {
    let d = abs(fract(coord / spacing - 0.5) - 0.5) * spacing;
    return 1.0 - smoothstep(0.0, w * 1.5, d);
}

// Un eje de la rejilla: líneas cada `spacing` a lo largo de una coordenada,
// con su propio ancho por píxel `w`. En el plano visto en perspectiva los dos
// ejes de pantalla no comparten escala (uno es rasante y otro no), así que
// cada familia se resuelve por separado. Devuelve (línea, tinte).
fn axis(coord: f32, w: f32, spacing: f32, weight: f32) -> vec2f {
    let p = spacing / max(w, 1e-5); // píxeles por celda
    // Nítido con la celda de sobra; se apaga de forma gradual hacia lo
    // sub-píxel para fundirse con el horizonte sin corte brusco.
    let sharp = smoothstep(0.8, 4.0, p);
    let line = line_mask(coord, spacing, w) * weight * sharp;
    // Promedio real de la máscara en la celda: el perfil smoothstep de ~1.5 px
    // aporta 0,75·w/spacing sin saturar y 0,5 cuando las líneas ya se solapan
    // (∫ smoothstep = mitad del ancho). Antes se usaba la cobertura entera
    // (1) y el velo del horizonte salía al doble de su media verdadera.
    let coverage = clamp(0.75 * w / spacing, 0.0, 0.5);
    // El tinte se desvanece cuando la celda es diminuta (horizonte): si no,
    // la media acumulada pinta una banda gruesa y clara sobre el suelo.
    let horizon_fade = smoothstep(0.02, 0.30, p);
    let tint = coverage * weight * (1.0 - sharp) * horizon_fade;
    return vec2f(line, tint);
}

// Un nivel de rejilla: color, alfa de línea y alfa de tinte. La línea es
// nítida mientras la celda mide varios píxeles; cuando se vuelve sub-píxel
// queda su cobertura media como tinte.
struct Level {
    color: vec3f,
    line: f32,
    tint: f32,
}

fn level(coord: vec2f, w: vec2f, spacing: f32, weight: f32, line_color: vec3f) -> Level {
    let x = axis(coord.x, w.x, spacing, weight);
    let z = axis(coord.y, w.y, spacing, weight);
    // Línea: la familia más fuerte. Tinte: el máximo de ambas (sumar las dos
    // familias casi duplicaba el velo del horizonte).
    return Level(line_color, max(x.x, z.x), max(x.y, z.y));
}

struct FSOut {
    @location(0) color: vec4f,
    @builtin(frag_depth) depth: f32,
}

@fragment
fn fs_main(input: VSOut) -> FSOut {
    var out: FSOut;

    // Rayo del píxel por desproyección: del plano cercano (z=1 en reverse-Z)
    // a un plano intermedio (z=0.5), ambos con w finito.
    let near_h = push.inv_view_proj * vec4f(input.ndc, 1.0, 1.0);
    let mid_h = push.inv_view_proj * vec4f(input.ndc, 0.5, 1.0);
    let origin = camera.camera_pos.xyz;
    let dir = normalize(mid_h.xyz / mid_h.w - near_h.xyz / near_h.w);

    // Solo píxeles cuyo rayo corta el plano de la rejilla delante de la cámara.
    if (abs(dir.y) < 1e-6) {
        discard;
    }
    let t = (GRID_Y - origin.y) / dir.y;
    if (t <= 0.0) {
        discard;
    }
    // Sin tope de distancia: el rayo corta el plano de la rejilla esté donde
    // esté. La guarda de dir.y es la única que evita el desbordamiento a
    // infinito.
    let world = origin + t * dir;

    // Profundidad real del punto del plano (reverse-Z: z/w en [0,1]).
    let clip = camera.view_proj * vec4f(world, 1.0);
    out.depth = max(clip.z / clip.w - 1e-6, 0.0);

    // Derivadas una sola vez: ancho de un píxel en unidades de mundo.
    let wx = max(fwidth(world.x), 1e-5);
    let wz = max(fwidth(world.z), 1e-5);
    let w = vec2f(wx, wz);

    // Desvanecimiento por distancia y altura de cámara.
    let dist = length(world - camera.camera_pos.xyz);
    let cam_height = abs(camera.camera_pos.y);
    let fade_end = clamp(max(cam_height * 2.0, 200.0), 200.0, 500.0);
    let fade_start = fade_end * 0.4;
    let fade = 1.0 - smoothstep(fade_start, fade_end, dist);

    // De grueso a fino: cada nivel aporta sus líneas y su tinte por separado.
    let coarse = level(world.xz, w, 100.0, 0.38, vec3f(0.75));
    let major = level(world.xz, w, 10.0, 0.45, vec3f(0.65));
    let minor_raw = level(world.xz, w, 1.0, 0.28, vec3f(0.45));
    let minor_atten = 1.0 - smoothstep(0.3, 0.7, max(wx, wz));
    let minor = Level(minor_raw.color, minor_raw.line * minor_atten, minor_raw.tint * minor_atten);

    // Línea más fuerte de cualquier nivel y tinte más fuerte de cualquier
    // nivel. Componer la línea SOBRE el tinte (no elegir un único nivel) es
    // lo que evita que el tinte del nivel fino tape las líneas del grueso:
    // antes la rejilla "terminaba" en cuanto el nivel de 10 era sub-píxel.
    var line = coarse.line;
    var line_color = coarse.color;
    if (major.line > line) {
        line = major.line;
        line_color = major.color;
    }
    if (minor.line > line) {
        line = minor.line;
        line_color = minor.color;
    }
    var tint = coarse.tint;
    var tint_color = coarse.color;
    if (major.tint > tint) {
        tint = major.tint;
        tint_color = major.color;
    }
    if (minor.tint > tint) {
        tint = minor.tint;
        tint_color = minor.color;
    }

    let alpha = (line + tint * (1.0 - line)) * fade;
    var result = vec4f(
        (line_color * line + tint_color * tint * (1.0 - line)) / max(alpha, 1e-4),
        alpha,
    );

    // Eje X (z=0, a lo largo de X) en rojo; eje Z (x=0, a lo largo de Z) en
    // azul. Ancho constante en píxeles (~1.5 px) vía fwidth: llegan casi al
    // horizonte sin aliasing.
    if (abs(world.z) < wz) {
        result = vec4f(1.0, 0.2, 0.2, 0.9);
    }
    if (abs(world.x) < wx) {
        result = vec4f(0.2, 0.2, 1.0, 0.9);
    }
    if (result.a <= 0.005) {
        discard;
    }
    out.color = result;
    return out;
}
