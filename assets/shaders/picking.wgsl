// Pass de picking del editor (D84/D89): cada ítem se dibuja con un color
// plano único (sin textura ni luz) en un destino UNORM; el píxel leído
// bajo el cursor codifica la entidad y el alfa la profundidad monótona
// (reverse-Z: cerca = valor mayor), que el contorno usa para decidir en
// qué lado de la silueta pintar. Mismo UBO de cámara que la escena.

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
    uv_tiling: vec2f,
    uv_offset: vec2f,
    uv_rotation: f32,
    _padding: vec3f,
}

var<immediate> push: Push;

struct VSOut {
    @builtin(position) position: vec4f,
    @location(0) view_dist: f32,
}

@vertex
fn vs_main(@location(0) position: vec3f) -> VSOut {
    var out: VSOut;
    let world = push.model * vec4f(position, 1.0);
    out.position = camera.view_proj * world;
    out.view_dist = -(camera.view * world).z;
    return out;
}

struct FSOut {
    @location(0) color: vec4f,
    @builtin(frag_depth) depth: f32,
}

@fragment
fn fs_main(input: VSOut) -> FSOut {
    // El mismo valor monótono va al alfa y a la profundidad real del pass:
    // el orden entre píxeles se conserva aunque no sea el z_ndc exacto.
    let depth = clamp(0.1 / max(input.view_dist, 0.1), 0.0, 1.0);
    var out: FSOut;
    // El alfa vuelve a ser 1 (D92): la composición ya no usa la profundidad
    // de la máscara (cuantizada a 8 bits se aplana de lejos), sino que
    // muestrea el depth real de la escena. frag_depth sí sigue siendo la
    // profundidad monótona para el test del propio pass.
    out.color = vec4f(push.color.rgb, push.color.a);
    out.depth = depth;
    return out;
}
