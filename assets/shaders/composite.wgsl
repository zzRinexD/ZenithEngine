// Pass de composición del contorno de selección del editor (D87).
// Lee la escena ya renderizada y la máscara de picking (UNORM, color plano
// por entidad) y pinta de blanco los píxeles fuera de la entidad
// seleccionada que estén a <= thickness de su silueta visible. Alfa de
// salida siempre 1 (la escena puede traer alfa 0 donde la rejilla no
// pinta, y egui premultiplica al subir la textura: ver D82).

struct Push {
    thickness: f32,
    _pad0: f32,
    _pad1: f32,
    _pad2: f32,
    id: vec4f,
}

var<immediate> push: Push;

@group(0) @binding(0) var scene_img: texture_2d<f32>;
@group(0) @binding(1) var mask_img: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4f {
    var corners = array<vec2f, 3>(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
    return vec4f(corners[index], 0.0, 1.0);
}

fn is_selected(color: vec3f) -> bool {
    return all(abs(color - push.id.rgb) < vec3f(0.0015));
}

@fragment
fn fs_main(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let coord = vec2i(position.xy);
    let scene = textureLoad(scene_img, coord, 0).rgb;
    let center = textureLoad(mask_img, coord, 0).rgb;
    if (is_selected(center)) {
        return vec4f(scene, 1.0);
    }
    // D88: solo se pinta sobre fondo (máscara negra). Si el píxel pertenece
    // a otra entidad nunca se pinta, aunque esté a <= thickness de la
    // seleccionada (p. ej. el cubo apoyado sobre el plano): el anillo se
    // interrumpe en la oclusión en vez de contornear al otro objeto.
    if (any(center >= vec3f(0.0015))) {
        return vec4f(scene, 1.0);
    }
    let dims = textureDimensions(mask_img);
    let t = i32(push.thickness);
    for (var dy = -t; dy <= t; dy = dy + 1) {
        for (var dx = -t; dx <= t; dx = dx + 1) {
            let c = coord + vec2i(dx, dy);
            if (all(c >= vec2i(0, 0)) && all(c < vec2i(dims))) {
                if (is_selected(textureLoad(mask_img, c, 0).rgb)) {
                    return vec4f(1.0, 1.0, 1.0, 1.0);
                }
            }
        }
    }
    return vec4f(scene, 1.0);
}
