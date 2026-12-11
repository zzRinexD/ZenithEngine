// Pass de composición del contorno perpetuo del editor (D94).
// Lee la escena ya renderizada y la silueta completa de la entidad
// seleccionada (renderizada sin test de profundidad: incluye lo tapado)
// y pinta el anillo blanco de 2 px dilatando esa silueta, siempre encima
// de todo lo demás, sin comparar profundidades ni entidades. Una sola
// regla: píxel fuera de la silueta a <= thickness de ella -> blanco;
// dentro de la silueta o lejos de ella -> escena tal cual. Sustituye a
// las reglas por contacto/superposición de D91-D93, que quedan como
// histórico: el anillo perpetuo las contradice a propósito (la silueta
// del plano se dibuja sobre el cubo que lo tapa, y viceversa).
// Alfa de salida siempre 1 (la escena puede traer alfa 0 donde la
// rejilla no pinta, y egui premultiplica al subir la textura: ver D82).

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

fn load_mask(c: vec2i) -> vec4f {
    return textureLoad(mask_img, c, 0);
}

fn is_selected_rgb(rgb: vec3f) -> bool {
    return all(abs(rgb - push.id.rgb) < vec3f(0.0015));
}

@fragment
fn fs_main(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let coord = vec2i(position.xy);
    let dims = vec2i(textureDimensions(mask_img));
    let scene = textureLoad(scene_img, coord, 0).rgb;
    if (is_selected_rgb(load_mask(coord).rgb)) {
        return vec4f(scene, 1.0);
    }
    let t = i32(push.thickness);
    for (var dy = -t; dy <= t; dy = dy + 1) {
        for (var dx = -t; dx <= t; dx = dx + 1) {
            let c = coord + vec2i(dx, dy);
            if (all(c >= vec2i(0, 0)) && all(c < dims) && is_selected_rgb(load_mask(c).rgb)) {
                return vec4f(1.0, 1.0, 1.0, 1.0);
            }
        }
    }
    return vec4f(scene, 1.0);
}
