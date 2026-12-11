// Pass de composición del contorno de selección del editor (D87/D92).
// Lee la escena ya renderizada, la máscara de picking (UNORM: RGB =
// entidad) y el depth real de la escena (D32: comparar contra el alfa
// cuantizado de la máscara fallaba de lejos) y pinta el anillo blanco
// de 2 px alrededor de la silueta visible de la seleccionada, con una
// regla asimétrica que nunca pinta sobre otra entidad:
//   - hacia fuera, solo sobre fondo;
//   - hacia dentro (sobre la propia entidad) solo junto a entidades que
//     quedan DETRÁS de la seleccionada de sobra (depth menor: más lejos,
//     en reverse-Z, con margen del 8 %: la vecina «pegada» en un contacto
//     no cuenta, D93). Junto a una entidad que la tapa no se pinta nada:
//     ese borde lo genera la superposición, no la silueta (D91).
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
@group(0) @binding(2) var depth_img: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4f {
    var corners = array<vec2f, 3>(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
    return vec4f(corners[index], 0.0, 1.0);
}

fn load_mask(c: vec2i) -> vec4f {
    return textureLoad(mask_img, c, 0);
}

fn load_depth(c: vec2i) -> f32 {
    return textureLoad(depth_img, c, 0).r;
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
        // Dentro: pintar solo junto a una entidad que queda detrás
        // (alfa menor = más lejos). Si la vecina tapa a esta (alfa
        // mayor), el borde lo genera la superposición: no se pinta.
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
                // Vecina detrás de sobra (depth menor en reverse-Z por un
                // margen relativo del 8 %): se pinta. Vecina pegada en un
                // contacto (depth casi igual) o delante (depth mayor):
                // borde de contacto/superposición, no se pinta (D93).
                if (load_depth(c) < load_depth(coord) * 0.92) {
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

    // Otra entidad: nunca se pinta (D88/D90).
    return vec4f(scene, 1.0);
}
