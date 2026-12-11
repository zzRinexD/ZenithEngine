// Pass de composición del contorno de selección del editor (D87/D89).
// Lee la escena ya renderizada y la máscara de picking (UNORM: RGB =
// entidad, alfa = profundidad reverse-Z monótona) y pinta el anillo
// blanco de 2 px alrededor de la silueta visible de la seleccionada:
//   - hacia fuera, sobre fondo o sobre entidades que quedan detrás;
//   - hacia dentro (sobre la propia entidad) junto a entidades que la
//     tapan, para que el anillo no se interrumpa ni pinte a la otra.
// La comparación de profundidad es direccional (rayos cardinales): un
// píxel de otra entidad solo se pinta si la seleccionada está delante de
// él en esa dirección; cualquier píxel de la ventana en diagonal o de
// otra zona no cuenta (D89: el plano delante-abajo del cubo no debe
// contornear al cubo).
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

fn is_background(rgb: vec3f) -> bool {
    return all(rgb < vec3f(0.0015));
}

fn in_bounds(c: vec2i, dims: vec2i) -> bool {
    return all(c >= vec2i(0, 0)) && all(c < dims);
}

@fragment
fn fs_main(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let coord = vec2i(position.xy);
    let dims = vec2i(textureDimensions(mask_img));
    let scene = textureLoad(scene_img, coord, 0).rgb;
    let center = load_mask(coord);
    let t = i32(push.thickness);
    var dirs = array<vec2i, 4>(vec2i(1, 0), vec2i(-1, 0), vec2i(0, 1), vec2i(0, -1));

    if (is_selected_rgb(center.rgb)) {
        // Dentro: pintar solo junto a otra entidad que tapa (más cerca),
        // siguiendo los rayos cardinales hasta el primer píxel no
        // seleccionado de cada dirección.
        for (var d = 0; d < 4; d = d + 1) {
            for (var s = 1; s <= t; s = s + 1) {
                let c = coord + dirs[d] * s;
                if (!in_bounds(c, dims)) {
                    break;
                }
                let n = load_mask(c);
                if (is_selected_rgb(n.rgb)) {
                    continue;
                }
                if (is_background(n.rgb)) {
                    break;
                }
                if (n.a > center.a) {
                    return vec4f(1.0, 1.0, 1.0, 1.0);
                }
                break;
            }
        }
        return vec4f(scene, 1.0);
    }

    if (is_background(center.rgb)) {
        // Fondo: anillo fuera si la seleccionada está cerca en ventana
        // completa (el fondo siempre queda detrás).
        for (var dy = -t; dy <= t; dy = dy + 1) {
            for (var dx = -t; dx <= t; dx = dx + 1) {
                let c = coord + vec2i(dx, dy);
                if (in_bounds(c, dims) && is_selected_rgb(load_mask(c).rgb)) {
                    return vec4f(1.0, 1.0, 1.0, 1.0);
                }
            }
        }
        return vec4f(scene, 1.0);
    }

    // Otra entidad: pintar solo si en alguna dirección cardinal la
    // seleccionada está delante de este píxel antes de que aparezca
    // fondo u otra entidad.
    for (var d = 0; d < 4; d = d + 1) {
        for (var s = 1; s <= t; s = s + 1) {
            let c = coord + dirs[d] * s;
            if (!in_bounds(c, dims)) {
                break;
            }
            let n = load_mask(c);
            if (is_background(n.rgb)) {
                break;
            }
            if (is_selected_rgb(n.rgb)) {
                if (n.a > center.a) {
                    return vec4f(1.0, 1.0, 1.0, 1.0);
                }
                break;
            }
            // Otra entidad distinta: seguir el rayo (puede haber una
            // franja fina de otra entidad delante de la seleccionada).
        }
    }
    return vec4f(scene, 1.0);
}
